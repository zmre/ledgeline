//! A hand-written reader for QIF (Quicken Interchange Format) and QMTF
//! (Quicken for Mac's QIF variant), as Banktivity, Quicken, Moneydance and
//! GnuCash write them.
//!
//! This module only reads the file into its own records. Turning those into
//! balanced transactions (transfers, splits, opening balances, ids) is
//! [`crate::qif_import`]'s job.
//!
//! # The shape of a file
//!
//! A QIF file is a run of lines. A line starting with `!` is a header that
//! says what the lines below it are; every other line is one field, keyed by
//! its first character, and a line holding only `^` ends a record:
//!
//! ```text
//! !Account            <- an account record follows; the register below is its
//! NChecking
//! TBank
//! ^
//! !Type:Bank          <- register records for that account
//! D1/ 5'26
//! T-42.50
//! PCorner Grocer
//! LFood:Groceries/Household
//! ^
//! ```
//!
//! - `!Type:Bank|Cash|CCard|Oth A|Oth L|Invst` open a register. Its account is
//!   whichever `!Account` record came last, or none in a single-account file.
//! - `!Account` records list accounts. Between `!Option:AutoSwitch` and
//!   `!Clear:AutoSwitch` they are only a list and do not choose the register's
//!   account.
//! - `!Type:Cat`, `!Type:Class` and `!Type:Tag` list categories, classes and
//!   Quicken's tags; `!Type:Security` lists what an investment register holds.
//! - Every other header (`!Type:Memorized`, `!Type:Prices` …) is skipped,
//!   record by record.
//!
//! Banktivity writes one file per currency and repeats the whole account and
//! category list in each; a list entry seen twice is kept once.
//!
//! # A bad record is a problem, not a refusal
//!
//! A record with no date, or an amount that is no number, goes into
//! [`QifFile::problems`] with its line and its text, and the rest of the file
//! is read. Only a file that is no QIF at all, or whose dates contradict each
//! other, is refused.
//!
//! # No line goes quietly
//!
//! Every line is read, or is part of a listed problem, or is counted in
//! [`QifFile::ignored`] under its code. Notes get more care than that, because
//! a lost one is not noticed until it is needed years later. Besides the first
//! `M` line, a note can be
//!
//! - a second `M` line, or an `m`;
//! - a line that starts with an invisible character, such as a byte order mark
//!   left where two files were joined;
//! - a line that wrapped: one below a note that is no field of its own (see
//!   [`read_record`]);
//! - the sixth address line, which QIF keeps for a message.
//!
//! Those are [`QifRecord::more_notes`], apart from [`QifRecord::memo`].
//!
//! # Never a panic, never unbounded
//!
//! Input is capped at [`MAX_INPUT_BYTES`], decoded as UTF-8 or else
//! Windows-1252 (what Quicken for Windows writes), and every number is parsed
//! exactly into [`Dec`] with overflow refused rather than wrapped.
//!
//! # Dates
//!
//! QIF dates have no declared format. `1/ 5'98`, `01/05/1998`, `5.1.98` and
//! `1998-01-05` all occur, and `01/02/2026` is January or February depending on
//! the writer's locale. [`resolve_dates`] answers that once for the whole file:
//! month-first and day-first are each tried against every date, and the
//! reading that fits nearly all of them wins; the few it doesn't fit become
//! problems. When both fit every date, the [`DateFormatGuess::ambiguous`] flag
//! is set so the user is warned, exactly as for a QuickBooks export.

use crate::convert::MAX_INPUT_BYTES;
use crate::decimal::Dec;
use crate::qb_journal::{FixablePart, IgnoredLines, ImportProblem, ProblemReason, RecordFix};
use crate::rules::generate::DateFormatGuess;
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::sync::LazyLock;
use thiserror::Error;

/// The file extensions that mean QIF.
pub const EXTENSIONS: [&str; 2] = ["qif", "qmtf"];

/// How much of a value from the file an error message may quote.
const QUOTE_LIMIT: usize = 40;

/// How much of a record a problem may quote.
const RECORD_QUOTE_LIMIT: usize = 1000;

/// How many dates must fit only the file's order for each one that fits only
/// the other, for the file to have an order at all.
const DATE_ORDER_MAJORITY: usize = 3;

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

/// What kind of register a `!Type:` header opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegisterKind {
    Bank,
    Cash,
    CreditCard,
    OtherAsset,
    OtherLiability,
    Investment,
}

/// One `!Account` record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifAccount {
    pub name: String,
    /// The `T` line as written (`Bank`, `CCard`, `Oth A`, `Invst` …).
    pub kind: Option<String>,
    pub description: Option<String>,
    /// The `$` line: its balance on its last statement.
    pub balance: Option<Dec>,
    /// The `/` line: that statement's date, as written.
    pub balance_date: Option<String>,
}

/// One `!Type:Cat` record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifCategory {
    pub name: String,
    pub description: Option<String>,
    /// `I` was present: an income category.
    pub income: bool,
    /// `E` was present: an expense category.
    pub expense: bool,
    /// `T` was present: the category is tax-related.
    pub tax_related: bool,
    /// The `R` line: the tax schedule line it belongs on, as written.
    pub tax_schedule: Option<String>,
}

/// One `!Type:Class` record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifClass {
    pub name: String,
    pub description: Option<String>,
}

/// One `!Type:Tag` record: a tag as Quicken means it, which it writes where
/// other programs write a class.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifTag {
    pub name: String,
    pub description: Option<String>,
}

/// One `!Type:Security` record: the name investment records use in `Y`, and
/// its ticker symbol.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifSecurity {
    /// `N`: the name, as `Y` writes it.
    pub name: String,
    /// `S`: the ticker symbol, when the file gives one.
    pub symbol: Option<String>,
    /// `T`: `Stock`, `Mutual Fund` …
    pub kind: Option<String>,
}

/// One split line group: `S` (category or `[Account]`), `E` (memo), `$`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifSplit {
    /// Raw `S` text, class included: `Food:Groceries/Household`, `[Savings]`.
    pub category: Option<String>,
    pub memo: Option<String>,
    /// The rest of a memo that wrapped onto lines of its own.
    pub more_notes: Vec<String>,
    /// Same sign convention as the record's total: the splits add up to it.
    pub amount: Option<Dec>,
}

/// One register record, fields as written apart from numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifRecord {
    /// The 1-based line of the record's first field, for error messages.
    pub line: usize,
    /// Raw `D` text; resolved with the whole file's other dates.
    pub date: Option<String>,
    /// `T`, or `U` when there is no `T`.
    pub amount: Option<Dec>,
    pub payee: Option<String>,
    /// The first `M` line.
    pub memo: Option<String>,
    /// Every other note the record holds. Apart from `memo`, which describes
    /// a transaction with no payee.
    pub more_notes: Vec<String>,
    /// `N` in a non-investment register: a check or reference number.
    pub number: Option<String>,
    /// The `C` line's first character, if any.
    pub status: Option<char>,
    /// Raw `L` text, class included.
    pub category: Option<String>,
    /// What `MiscExp` was for, or what `MiscInc` came from, when `L` has an account
    /// as well: `LFees|[Checking]`. Then `category` is that account.
    pub purpose: Option<String>,
    pub splits: Vec<QifSplit>,
    /// `N` in an investment register: `Buy`, `SellX`, `Div` …
    pub action: Option<String>,
    /// `Y`.
    pub security: Option<String>,
    /// `I`.
    pub price: Option<Dec>,
    /// `Q`.
    pub quantity: Option<Dec>,
    /// `O`.
    pub commission: Option<Dec>,
    /// `$` in an investment register: the amount moved to or from `L`.
    pub transfer_amount: Option<Dec>,
    /// Where the record is in [`QifFile::text`].
    pub span: Range<usize>,
}

/// One register: the account it belongs to (when the file named one) and its
/// records, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QifRegister {
    pub account: Option<QifAccount>,
    /// The account the register's first record says it opens: Quicken starts a
    /// single-account export with `POpening Balance` and `L[Checking]`. Known
    /// even when the rest of that record can't be read, since it decides the
    /// name (and so the ids) of every other record.
    pub opens: Option<String>,
    pub kind: RegisterKind,
    pub records: Vec<QifRecord>,
}

/// A parsed file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QifFile {
    /// Every `!Account` record, first occurrence of each name only.
    pub accounts: Vec<QifAccount>,
    pub categories: Vec<QifCategory>,
    pub classes: Vec<QifClass>,
    pub tags: Vec<QifTag>,
    /// Every `!Type:Security` record, first occurrence of each name only.
    pub securities: Vec<QifSecurity>,
    pub registers: Vec<QifRegister>,
    /// Headers whose records were skipped (`!Type:Memorized` …), once each.
    pub skipped_sections: Vec<String>,
    /// The records that could not be read, in file order.
    pub problems: Vec<ImportProblem>,
    /// The lines nothing here uses, those of skipped sections included.
    pub ignored: Vec<IgnoredLines>,
    /// The whole file, decoded.
    pub text: String,
}

impl QifFile {
    /// `record`, which was read but can't be imported, as a problem.
    #[must_use]
    pub fn problem(
        &self,
        account: &str,
        record: &QifRecord,
        reason: ProblemReason,
    ) -> ImportProblem {
        ImportProblem {
            line: record.line,
            account: Some(account.to_string()),
            text: record_text(&self.text, record.span.clone()),
            reason,
            amount: record.amount,
            reconciled: record.status.is_some_and(is_reconciled),
        }
    }
}

/// Whether a `C` line's mark means reconciled, and not only cleared.
#[must_use]
pub fn is_reconciled(mark: char) -> bool {
    matches!(mark, 'x' | 'X' | 'r' | 'R')
}

/// Why a file was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum QifError {
    #[error("the file is empty")]
    Empty,
    #[error("the file is larger than the {limit}-byte limit")]
    TooLarge { limit: usize },
    #[error("this file has no QIF header (a line such as !Type:Bank or !Account)")]
    NotQif,
    #[error("the QIF file holds no transactions")]
    NoTransactions,
    #[error(
        "the dates in this QIF file fit neither month/day nor day/month order (line {line}: {value:?})"
    )]
    InconsistentDates { line: usize, value: String },
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Does `name` carry a QIF extension?
#[must_use]
pub fn has_qif_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Do these bytes start like a QIF file, whatever the file is called?
///
/// Conservative on purpose: the first non-blank line must be a QIF header
/// (`!Type:`, `!Account`, `!Option:` or `!Clear:`). No bank CSV starts that
/// way, so an ordinary statement still goes to the rules pipeline.
#[must_use]
pub fn sniff(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .is_some_and(|line| {
            let lower = line.to_ascii_lowercase();
            ["!type:", "!account", "!option:", "!clear:"]
                .iter()
                .any(|prefix| lower.starts_with(prefix))
        })
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Which section the lines being read belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    /// Before any header.
    #[default]
    None,
    AccountList,
    Categories,
    Classes,
    Tags,
    Securities,
    Register(RegisterKind),
    Skipped,
}

/// One field line.
#[derive(Debug, Clone, Copy)]
struct Field<'a> {
    /// Its first character, which says what it is.
    code: char,
    /// The rest of it, trimmed.
    value: &'a str,
    /// All of it, trimmed.
    text: &'a str,
    /// 1-based.
    line: usize,
    /// Where the line starts in the file's text.
    at: usize,
    /// Something invisible stood in front of the code.
    hidden: bool,
    /// A [`RecordFix`] gave the value, so its decimal mark is a `.`.
    given: bool,
}

impl Field<'_> {
    /// The decimal mark to read it with, in a file whose own is `mark`.
    fn mark(&self, mark: Option<char>) -> Option<char> {
        if self.given { Some('.') } else { mark }
    }

    /// Whether it is the record's amount, which can be written as both.
    fn is_total(&self) -> bool {
        matches!(self.code, 'T' | 'U')
    }
}

/// Parse `bytes` as QIF.
///
/// A file with no register records parses; refusing it is the importer's
/// decision.
///
/// # Errors
///
/// [`QifError::Empty`], [`QifError::TooLarge`], or [`QifError::NotQif`] when no
/// QIF header is found.
pub fn parse(bytes: &[u8]) -> Result<QifFile, QifError> {
    parse_with(bytes, &[])
}

/// [`parse`], with `fixes` standing in for what can't be read in the records
/// they name.
///
/// # Errors
///
/// As [`parse`].
pub fn parse_with(bytes: &[u8], fixes: &[RecordFix]) -> Result<QifFile, QifError> {
    if bytes.is_empty() {
        return Err(QifError::Empty);
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(QifError::TooLarge {
            limit: MAX_INPUT_BYTES,
        });
    }
    let mut text = decode(bytes);
    if !text.contains('\n') {
        // How a Mac ended its lines before OS X.
        text = text.replace('\r', "\n");
    }
    let mut reader = Reader::new(&text, fixes);
    let mut at = 0;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        reader.line(index + 1, at, raw);
        at += raw.len();
    }
    reader.flush();
    if !reader.saw_header {
        return Err(QifError::NotQif);
    }
    let mut file = reader.file;
    file.text = text;
    Ok(file)
}

/// UTF-8 when the bytes are valid UTF-8, otherwise Windows-1252, which every
/// byte decodes under.
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// Characters that take no space on screen and mean nothing in front of a
/// field: control characters, soft hyphens, zero-width and direction marks,
/// byte order marks.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{feff}'
        )
}

/// A byte order mark in a file that isn't UTF-8 throughout, and so is read as
/// Windows-1252.
const MISREAD_MARK: &str = "ï»¿";

/// `line` from its first character that shows.
fn visible(line: &str) -> &str {
    let shows = |line: &'_ str| -> usize {
        let rest = line.trim_start_matches(|c: char| c.is_whitespace() || is_invisible(c));
        line.len() - rest.len()
    };
    let mut line = &line[shows(line)..];
    while let Some(rest) = line.strip_prefix(MISREAD_MARK) {
        line = &rest[shows(rest)..];
    }
    line
}

/// The headers QIF defines, as they start.
const HEADERS: [&str; 4] = ["!type:", "!account", "!option:", "!clear:"];

struct Reader<'a> {
    text: &'a str,
    file: QifFile,
    section: Section,
    /// The header line that opened the section.
    header: String,
    autoswitch: bool,
    current_account: Option<QifAccount>,
    fields: Vec<Field<'a>>,
    saw_header: bool,
    /// The current register has had no record yet, good or bad.
    register_is_new: bool,
    fixes: &'a [RecordFix],
    /// See [`file_mark`].
    mark: Option<char>,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str, fixes: &'a [RecordFix]) -> Self {
        Self {
            text,
            file: QifFile::default(),
            section: Section::None,
            header: String::new(),
            autoswitch: false,
            current_account: None,
            fields: Vec::new(),
            saw_header: false,
            register_is_new: false,
            fixes,
            mark: file_mark(text),
        }
    }

    fn line(&mut self, number: usize, at: usize, raw: &'a str) {
        let line = raw.trim();
        let text = visible(line);
        let mut chars = text.chars();
        let Some(code) = chars.next() else {
            return;
        };
        if code == '!' {
            let key: String = text
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            let known = HEADERS.iter().any(|header| key.starts_with(header));
            // `!` in the middle of a record that opens no section is a note
            // that wrapped (`!Important`), not the end of the register.
            if known || self.fields.is_empty() {
                self.saw_header |= known;
                // A header with fields still pending ends that record: some
                // writers omit the final `^` before the next section.
                self.flush();
                self.open(text, &key);
                return;
            }
        }
        if text == "^" {
            self.flush();
            return;
        }
        self.fields.push(Field {
            code,
            value: chars.as_str().trim(),
            text,
            line: number,
            at,
            hidden: text.len() != line.len(),
            given: false,
        });
    }

    /// Open the section `line` heads. `key` is `line` in lower case with no
    /// spaces.
    fn open(&mut self, line: &str, key: &str) {
        let section = match key {
            "!option:autoswitch" => {
                self.autoswitch = true;
                return;
            }
            "!clear:autoswitch" => {
                self.autoswitch = false;
                return;
            }
            "!account" => Section::AccountList,
            "!type:cat" => Section::Categories,
            "!type:class" => Section::Classes,
            "!type:tag" => Section::Tags,
            "!type:security" => Section::Securities,
            "!type:bank" => Section::Register(RegisterKind::Bank),
            "!type:cash" => Section::Register(RegisterKind::Cash),
            "!type:ccard" => Section::Register(RegisterKind::CreditCard),
            "!type:otha" => Section::Register(RegisterKind::OtherAsset),
            "!type:othl" => Section::Register(RegisterKind::OtherLiability),
            "!type:invst" | "!type:port" => Section::Register(RegisterKind::Investment),
            _ => {
                let name = clip(line);
                if !self.file.skipped_sections.contains(&name) {
                    self.file.skipped_sections.push(name);
                }
                Section::Skipped
            }
        };
        if let Section::Register(kind) = section {
            self.file.registers.push(QifRegister {
                account: self.current_account.clone(),
                opens: None,
                kind,
                records: Vec::new(),
            });
            self.register_is_new = true;
        }
        self.section = section;
        self.header = clip(line);
    }

    /// End the record whose fields are pending.
    fn flush(&mut self) {
        let mut fields = std::mem::take(&mut self.fields);
        if fields.is_empty() {
            return;
        }
        match self.section {
            Section::None | Section::Skipped => {
                fields.iter().for_each(|field| self.ignore(field));
            }
            Section::AccountList => self.account(&fields),
            Section::Categories => self.category(&fields),
            Section::Classes => self.class(&fields),
            Section::Tags => self.tag(&fields),
            Section::Securities => self.security(&fields),
            Section::Register(kind) => self.record(kind, &fields),
        }
        fields.clear();
        self.fields = fields;
    }

    /// Count a line nothing reads.
    fn ignore(&mut self, field: &Field<'_>) {
        let known = self
            .file
            .ignored
            .iter_mut()
            .find(|lines| lines.code == field.code && lines.section == self.header);
        match known {
            Some(lines) => lines.lines.push(field.line),
            None => self.file.ignored.push(IgnoredLines {
                section: self.header.clone(),
                code: field.code,
                lines: vec![field.line],
                example: clip(field.text),
            }),
        }
    }

    /// One list record's value for each of `codes`: the first that isn't
    /// empty, or `""` for a code that is only there as a flag. Every other
    /// line is counted as ignored, and so is the whole record when `codes[0]`,
    /// the name, is missing.
    fn pick<const N: usize>(
        &mut self,
        fields: &[Field<'a>],
        codes: [char; N],
    ) -> Option<[Option<&'a str>; N]> {
        let mut picked = [None; N];
        let mut spare: Vec<&Field<'_>> = Vec::new();
        for field in fields {
            match codes.iter().position(|code| *code == field.code) {
                Some(slot) if picked[slot].is_none_or(str::is_empty) => {
                    picked[slot] = Some(field.value);
                }
                Some(slot) if field.value.is_empty() || picked[slot] == Some(field.value) => {}
                _ => spare.push(field),
            }
        }
        let named = picked[0].is_some_and(|name| !name.is_empty());
        if named {
            spare.into_iter().for_each(|field| self.ignore(field));
            Some(picked)
        } else {
            fields.iter().for_each(|field| self.ignore(field));
            None
        }
    }

    fn account(&mut self, fields: &[Field<'a>]) {
        let codes = ['N', 'T', 'D', '$', '/'];
        let Some([name, kind, description, balance, balance_date]) = self.pick(fields, codes)
        else {
            return;
        };
        let account = QifAccount {
            name: name.unwrap_or_default().to_string(),
            kind: kind.and_then(non_empty),
            description: description.and_then(non_empty),
            balance: balance
                .filter(|value| !is_unclear(value, self.mark))
                .and_then(|value| amount(value, self.mark).ok().flatten()),
            balance_date: balance_date.and_then(non_empty),
        };
        if !self.autoswitch {
            self.current_account = Some(account.clone());
        }
        match self
            .file
            .accounts
            .iter_mut()
            .find(|a| a.name == account.name)
        {
            None => self.file.accounts.push(account),
            Some(known) if known.balance.is_none() => {
                known.balance = account.balance;
                known.balance_date = account.balance_date;
            }
            Some(_) => {}
        }
    }

    fn category(&mut self, fields: &[Field<'a>]) {
        let codes = ['N', 'D', 'I', 'E', 'T', 'R'];
        let Some([name, description, income, expense, tax, schedule]) = self.pick(fields, codes)
        else {
            return;
        };
        let category = QifCategory {
            name: name.unwrap_or_default().to_string(),
            description: description.and_then(non_empty),
            income: income.is_some(),
            expense: expense.is_some(),
            tax_related: tax.is_some(),
            tax_schedule: schedule.and_then(non_empty),
        };
        if !self.file.categories.iter().any(|c| c.name == category.name) {
            self.file.categories.push(category);
        }
    }

    fn class(&mut self, fields: &[Field<'a>]) {
        let Some([name, description]) = self.pick(fields, ['N', 'D']) else {
            return;
        };
        let class = QifClass {
            name: name.unwrap_or_default().to_string(),
            description: description.and_then(non_empty),
        };
        if !self.file.classes.iter().any(|c| c.name == class.name) {
            self.file.classes.push(class);
        }
    }

    fn tag(&mut self, fields: &[Field<'a>]) {
        let Some([name, description]) = self.pick(fields, ['N', 'D']) else {
            return;
        };
        let tag = QifTag {
            name: name.unwrap_or_default().to_string(),
            description: description.and_then(non_empty),
        };
        if !self.file.tags.iter().any(|t| t.name == tag.name) {
            self.file.tags.push(tag);
        }
    }

    fn security(&mut self, fields: &[Field<'a>]) {
        let Some([name, symbol, kind]) = self.pick(fields, ['N', 'S', 'T']) else {
            return;
        };
        let security = QifSecurity {
            name: name.unwrap_or_default().to_string(),
            symbol: symbol.and_then(non_empty),
            kind: kind.and_then(non_empty),
        };
        if !self.file.securities.iter().any(|s| s.name == security.name) {
            self.file.securities.push(security);
        }
    }

    /// One register record: into its register, or the problem list.
    fn record(&mut self, kind: RegisterKind, fields: &[Field<'a>]) {
        let mut read = read_record(kind, fields, self.mark);
        let fixed;
        let mut fields = fields;
        let lines = fields.first().map_or(0, |f| f.line)..=fields.last().map_or(0, |f| f.line);
        if let Some(fix) = self.fixes.iter().find(|fix| lines.contains(&fix.line)) {
            let span = read.record.span.clone();
            fixed = with_fix(kind, fields, &read, fix, self.mark);
            fields = &fixed;
            read = read_record(kind, fields, self.mark);
            read.record.span = span;
        }
        let first_of_register = std::mem::take(&mut self.register_is_new);
        let Some(register) = self.file.registers.last_mut() else {
            return;
        };
        if first_of_register {
            register.opens = opened_account(&read.record);
        }
        match read.problem {
            None => {
                register.records.push(read.record);
                read.unused.iter().for_each(|at| self.ignore(&fields[*at]));
            }
            Some((line, reason)) => {
                let account = register
                    .account
                    .as_ref()
                    .map(|account| account.name.clone());
                let problem = ImportProblem {
                    line,
                    account: account.or_else(|| register.opens.clone()),
                    text: record_text(self.text, read.record.span.clone()),
                    reason,
                    amount: read.record.amount,
                    reconciled: read.record.status.is_some_and(is_reconciled),
                };
                self.file.problems.push(problem);
            }
        }
    }
}

/// `fields` with what `fix` says in place of what `read`, their first reading,
/// couldn't use.
///
/// A record that reads well but is named by a fix has a date that means
/// nothing in the order the file's other dates are in ([`resolve_dates`]).
fn with_fix<'a>(
    kind: RegisterKind,
    fields: &[Field<'a>],
    read: &ReadRecord,
    fix: &'a RecordFix,
    mark: Option<char>,
) -> Vec<Field<'a>> {
    let mut fields = fields.to_vec();
    let mut problem = read.problem.clone();
    if problem.is_none()
        && let Some(date) = fix.date.as_deref()
    {
        for field in &mut fields {
            if field.code == 'D' && Some(field.value) == read.record.date.as_deref() {
                field.value = date;
            }
        }
    }
    // Each pass settles one part of the record.
    while let Some((line, reason)) = problem.take() {
        let (code, value) = match (reason.fixable(), &fix.date, &fix.amount) {
            (Some(FixablePart::Date), Some(date), _) => ('D', date.as_str()),
            (Some(FixablePart::Amount), _, Some(amount)) => ('T', amount.as_str()),
            _ => break,
        };
        let wrong = match reason {
            ProblemReason::UnreadableDate { .. }
            | ProblemReason::UnreadableAmount { .. }
            | ProblemReason::UnclearAmount { .. } => {
                fields.iter().position(|field| field.line == line)
            }
            _ => None,
        };
        match wrong {
            Some(at) => {
                let wrong = fields[at];
                let figure = figure_of(wrong.value);
                // The total can be written again, as `U` or as `T`.
                let is_same = |field: &Field<'_>| {
                    wrong.is_total() && field.is_total() && figure_of(field.value) == figure
                };
                for (other, field) in fields.iter_mut().enumerate() {
                    if other == at || is_same(field) {
                        field.value = value;
                        field.given = true;
                    }
                }
            }
            None => {
                let Some(first) = fields.first().copied() else {
                    break;
                };
                fields.insert(
                    0,
                    Field {
                        code,
                        value,
                        text: value,
                        hidden: false,
                        given: true,
                        ..first
                    },
                );
            }
        }
        problem = read_record(kind, &fields, mark)
            .problem
            .filter(|next| *next != (line, reason));
    }
    fields
}

/// The account `record` opens, when it is an opening balance: `L[Checking]`.
fn opened_account(record: &QifRecord) -> Option<String> {
    let payee = record.payee.as_deref()?.trim();
    if !payee.eq_ignore_ascii_case(OPENING_BALANCE) {
        return None;
    }
    let (category, _) = category_and_class(record.category.as_deref()?);
    non_empty(bracketed(category)?)
}

/// `Food:Groceries/Class` as its category and its class. In `[Joint A/B]/Class`
/// the first `/` is part of the account's name.
pub(crate) fn category_and_class(raw: &str) -> (&str, &str) {
    let raw = raw.trim();
    let after_account = raw.match_indices(']').find_map(|(at, _)| {
        let (account, rest) = raw.split_at(at + 1);
        match rest.trim_start() {
            "" => Some((account, "")),
            rest => rest.strip_prefix('/').map(|class| (account, class)),
        }
    });
    let (category, class) = after_account
        .filter(|_| raw.starts_with('['))
        .or_else(|| raw.split_once('/'))
        .unwrap_or((raw, ""));
    (category.trim(), class.trim())
}

/// `Fees/Class|[Checking]/Class` as what it was for and where the money is.
pub(crate) fn two_sides(raw: &str) -> Option<(&str, &str)> {
    let (purpose, account) = raw.split_once('|')?;
    let account = account.trim();
    bracketed(category_and_class(account).0)?;
    Some((purpose.trim(), account))
}

/// Whether `action` is a fee or an income that no other action is for. Only those
/// have a category and an account.
pub(crate) fn is_miscellaneous(action: Option<&str>) -> bool {
    let action = action.unwrap_or("").trim().to_ascii_lowercase();
    ["miscexp", "miscexpx", "miscinc", "miscincx"].contains(&action.as_str())
}

/// `[Savings]` as `Savings`.
pub(crate) fn bracketed(category: &str) -> Option<&str> {
    let inside = category.strip_prefix('[')?.strip_suffix(']')?;
    Some(inside.trim())
}

/// The payee Quicken gives the record that opens an account.
pub(crate) const OPENING_BALANCE: &str = "Opening Balance";

/// `Some(value)` unless it is empty.
fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// Which note a line belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Note {
    /// The record's own.
    Record,
    /// The split's at this index.
    Split(usize),
}

/// What became of one line.
enum Use {
    Read,
    /// It is a note, so the line below may be the rest of it.
    Note(Note),
    /// No field of this record.
    Spare,
    /// Read, in place of an earlier line, which is spare now.
    Instead(Spare),
    /// A field QIF defines and nothing here uses.
    Unused,
}

/// A line that is no field of the record.
#[derive(Clone, Copy)]
struct Spare {
    /// Its index among the record's lines.
    at: usize,
    /// The note right above it, which it is then the rest of.
    wraps: Option<Note>,
}

/// One field's value, and the line it came from.
struct Slot<T> {
    held: Option<(T, Spare)>,
}

impl<T: PartialEq + Copy> Slot<T> {
    const EMPTY: Self = Self { held: None };

    fn get(&self) -> Option<T> {
        self.held.map(|(value, _)| value)
    }

    /// Is a value held whose line can't be the rest of a note?
    fn is_settled(&self) -> bool {
        self.held.is_some_and(|(_, from)| from.wraps.is_none())
    }

    /// Hold `value` unless a value is held already.
    fn first(&mut self, value: T, from: Spare) -> Use {
        match self.held {
            Some((held, _)) if held != value => Use::Spare,
            Some(_) => Use::Read,
            None => {
                self.held = Some((value, from));
                Use::Read
            }
        }
    }

    /// Hold `value` in place of what is held.
    fn last(&mut self, value: T, from: Spare) -> Use {
        match self.held.replace((value, from)) {
            Some((held, old)) if held != value => Use::Instead(old),
            _ => Use::Read,
        }
    }
}

/// [`read_record`]'s answer.
struct ReadRecord {
    /// As far as it could be read, even when there is a problem.
    record: QifRecord,
    /// Indices of the lines nothing used.
    unused: Vec<usize>,
    /// Why the record can't be imported, and the line that is wrong.
    problem: Option<(usize, ProblemReason)>,
}

/// Build one register record from its lines.
///
/// # Lines that wrapped
///
/// QIF has no way to continue a line, but some programs write a long or
/// two-line note over several, so a line below a note can start with any
/// letter at all. It is taken for the rest of the note when it can't be a
/// field of its own:
///
/// - its code means nothing here (`and Bob`);
/// - its field was already filled, or is filled again further down (`Lunch
///   with Ann`, then `LDining`);
/// - its value isn't what the code needs (`Tom paid`, `Coffee`);
/// - it would start a split (`Sent by post`) in a record with no split
///   amounts.
///
/// A line that could be either is read as the field.
///
/// # Two records in one
///
/// A second date or total that isn't the first means the `^` between two
/// records is missing. Reading on would drop one of the two, so neither is
/// imported and the record is a problem.
fn read_record(kind: RegisterKind, fields: &[Field<'_>], mark: Option<char>) -> ReadRecord {
    let investment = kind == RegisterKind::Investment;
    let has_split_amounts = !investment && fields.iter().any(|field| field.code == '$');
    let mut record = QifRecord {
        line: fields.first().map_or(0, |field| field.line),
        span: fields.first().map_or(0, |field| field.at)
            ..fields.last().map_or(0, |field| field.at + field.text.len()),
        ..QifRecord::default()
    };
    // Each amount that can't be read, with its line.
    let mut bad_amounts: Vec<(usize, ProblemReason)> = Vec::new();
    // The first total that could be two numbers. `T` and `U` are one amount.
    let mut unclear_total: Option<String> = None;
    let mut splits = Splits::default();
    // The line, what is wrong, and whether it only repeats the first.
    let mut dated_again: Option<(usize, ProblemReason, bool)> = None;
    let mut totalled_again: Option<(usize, String, bool)> = None;
    let mut spare: Vec<Spare> = Vec::new();
    let mut unused: Vec<usize> = Vec::new();
    // Notes other than the first `M` and each split's first `E`.
    let mut notes: Vec<(usize, Note, &str)> = Vec::new();

    let mut date = Slot::EMPTY;
    let (mut total, mut total_u) = (Slot::EMPTY, Slot::EMPTY);
    // A `T` or `U` that is no number, settled once the record is read.
    let mut not_a_total: Option<Spare> = None;
    let mut payee = Slot::EMPTY;
    let mut number = Slot::EMPTY;
    let mut status = Slot::EMPTY;
    let mut category = Slot::EMPTY;
    let mut security = Slot::EMPTY;
    let mut price = Slot::EMPTY;
    let mut quantity = Slot::EMPTY;
    let mut commission = Slot::EMPTY;
    let mut moved = Slot::EMPTY;
    let mut address_lines = 0;

    let mut above: Option<Note> = None;
    for (at, field) in fields.iter().enumerate() {
        let wraps = above.take();
        let here = Spare { at, wraps };
        let value = field.value;
        let mark = field.mark(mark);
        let mut numeric = |slot: &mut Slot<Dec>| match amount(value, mark) {
            Ok(None) => Use::Read,
            Ok(Some(number)) => slot.last(number, here),
            Err(NotAnAmount) if wraps.is_some() => Use::Spare,
            Err(NotAnAmount) => {
                bad_amounts.push((
                    field.line,
                    ProblemReason::UnreadableAmount { value: clip(value) },
                ));
                Use::Read
            }
        };
        let used = match field.code {
            'D' | 'P' | 'N' | 'L' if value.is_empty() => Use::Read,
            'D' => {
                if let Some(first) = date.get()
                    && is_date(value)
                {
                    let two = ProblemReason::TwoDates {
                        first: clip(first),
                        second: clip(value),
                    };
                    if dated_again.as_ref().is_none_or(|(.., same)| *same) {
                        dated_again = Some((field.line, two, first == value));
                    }
                }
                date.first(value, here)
            }
            'P' => payee.first(value, here),
            'N' if wraps.is_some() && number.is_settled() => Use::Spare,
            'N' => number.last(value, here),
            'L' if wraps.is_some() && category.is_settled() => Use::Spare,
            'L' => category.last(value, here),
            'T' | 'U' => match amount(value, mark) {
                Ok(None) => Use::Read,
                Ok(Some(number)) if field.code == 'T' => {
                    if let Some(first) = total.get() {
                        let same = first == number;
                        // Under a note, a figure can be the rest of it.
                        if (same || wraps.is_none())
                            && totalled_again.as_ref().is_none_or(|(.., same)| *same)
                        {
                            totalled_again = Some((field.line, clip(value), same));
                        }
                    }
                    total.first(number, here)
                }
                Ok(Some(number)) => total_u.first(number, here),
                Err(NotAnAmount) if not_a_total.is_some() => Use::Spare,
                Err(NotAnAmount) => {
                    not_a_total = Some(here);
                    Use::Read
                }
            },
            'C' => match status_mark(value) {
                Some(mark) => status.last(mark, here),
                None if value.is_empty() => Use::Read,
                None => Use::Spare,
            },
            'M' | 'm' => {
                if field.code == 'M' && !field.hidden && record.memo.is_none() {
                    record.memo = non_empty(value);
                } else {
                    notes.push((at, Note::Record, value));
                }
                Use::Note(Note::Record)
            }
            'S' | 'E' if wraps == Some(Note::Record) && !has_split_amounts => Use::Spare,
            'S' => {
                let split = splits.category(&mut record.splits);
                record.splits[split].category = non_empty(value);
                Use::Read
            }
            'E' => {
                let split = splits.open(&mut record.splits, |split| split.memo.is_some());
                record.splits[split].memo = non_empty(value);
                Use::Note(Note::Split(split))
            }
            '$' if investment => numeric(&mut moved),
            '$' => match amount(value, mark) {
                Err(NotAnAmount) if wraps.is_some() => Use::Spare,
                Err(NotAnAmount) => {
                    bad_amounts.push((
                        field.line,
                        ProblemReason::UnreadableAmount { value: clip(value) },
                    ));
                    Use::Read
                }
                Ok(parsed) => {
                    let split = splits.open(&mut record.splits, |split| split.amount.is_some());
                    record.splits[split].amount = parsed;
                    Use::Read
                }
            },
            'Y' if investment => match value {
                "" => Use::Read,
                _ => security.last(value, here),
            },
            'I' if investment => numeric(&mut price),
            'Q' if investment => numeric(&mut quantity),
            'O' if investment => numeric(&mut commission),
            // Five lines of address, then one for a message.
            'A' => {
                address_lines += 1;
                match (value, address_lines) {
                    ("", _) => Use::Read,
                    (_, 6) => {
                        notes.push((at, Note::Record, value));
                        Use::Note(Note::Record)
                    }
                    _ => Use::Unused,
                }
            }
            code if is_unused_field(code, value) => Use::Unused,
            _ => Use::Spare,
        };
        let is_figure = matches!(field.code, 'T' | 'U' | '$')
            || (investment && matches!(field.code, 'I' | 'Q' | 'O'));
        if is_figure
            && matches!(used, Use::Read | Use::Instead(_))
            && is_unclear(value, field.mark(mark))
        {
            let figure = figure_of(value);
            let is_total = field.is_total();
            if !is_total || unclear_total.as_ref() != Some(&figure) {
                bad_amounts.push((
                    field.line,
                    ProblemReason::UnclearAmount { value: clip(value) },
                ));
            }
            if is_total {
                unclear_total.get_or_insert(figure);
            }
        }
        match used {
            Use::Read => {}
            Use::Note(note) => above = Some(note),
            Use::Spare => {
                spare.push(here);
                above = wraps;
            }
            Use::Instead(old) => spare.push(old),
            Use::Unused => unused.push(at),
        }
        // Whether one of these was the note going on is known only once the
        // record is read, so a third line may still belong to the note.
        let unsettled = not_a_total.is_some_and(|bad| bad.at == at);
        if matches!(field.code, 'L' | 'N') || unsettled {
            above = wraps;
        }
    }

    // The amount is `T`, or `U` when there is no `T`; they are meant to agree.
    match (&total.held, &total_u.held) {
        (Some((t, _)), Some((u, from))) if t != u => spare.push(*from),
        _ => {}
    }
    record.amount = total.get().or(total_u.get());
    if let Some(bad) = not_a_total {
        if total.held.is_some() || (record.amount.is_some() && bad.wraps.is_some()) {
            spare.push(bad);
        } else {
            let field = &fields[bad.at];
            bad_amounts.push((
                field.line,
                ProblemReason::UnreadableAmount {
                    value: clip(field.value),
                },
            ));
        }
    }

    for Spare { at, wraps } in spare {
        match wraps {
            Some(note) => notes.push((at, note, fields[at].text)),
            None => unused.push(at),
        }
    }
    notes.sort_by_key(|(at, ..)| *at);
    for (_, note, text) in notes {
        let (memo, more) = match note {
            Note::Record => (&record.memo, &mut record.more_notes),
            Note::Split(split) => {
                let split = &mut record.splits[split];
                (&split.memo, &mut split.more_notes)
            }
        };
        if !text.is_empty() && memo.as_deref() != Some(text) && !more.iter().any(|m| m == text) {
            more.push(text.to_string());
        }
    }

    let owned = |slot: &Slot<&str>| slot.get().map(str::to_string);
    record.date = owned(&date);
    record.payee = owned(&payee);
    record.category = owned(&category);
    record.security = owned(&security);
    if investment {
        record.action = owned(&number);
    } else {
        record.number = owned(&number);
    }
    if let Some((purpose, account)) = record.category.as_deref().and_then(two_sides)
        && is_miscellaneous(record.action.as_deref())
    {
        (record.purpose, record.category) = (non_empty(purpose), Some(account.to_string()));
    }
    record.status = status.get();
    record.price = price.get();
    record.quantity = quantity.get();
    record.commission = commission.get();
    record.transfer_amount = moved.get();

    let no_amount = !investment
        && record.amount.is_none()
        && record.splits.iter().all(|split| split.amount.is_none());
    bad_amounts.sort_by_key(|(line, _)| *line);
    let bad_amount = match &bad_amounts[..] {
        // A correction is one amount, and it can't be both.
        [(line, _), _, ..] => Some((
            *line,
            ProblemReason::SeveralBadAmounts {
                count: bad_amounts.len(),
            },
        )),
        _ => bad_amounts.pop(),
    };
    let two = match (dated_again, totalled_again) {
        (Some((line, two, false)), _) => Some((line, two)),
        // Two records of one day for one amount.
        (Some((line, two, true)), Some(_)) => Some((line, two)),
        (_, Some((line, second, false))) => Some((
            line,
            ProblemReason::TwoAmounts {
                first: total
                    .held
                    .map_or_else(String::new, |(_, from)| clip(fields[from.at].value)),
                second,
            },
        )),
        _ => None,
    };
    if two.is_some() {
        // Of which of the two?
        record.amount = None;
    }
    let problem = two.or_else(|| match date.held {
        None => Some((record.line, ProblemReason::MissingDate)),
        Some((raw, from)) if !is_date(raw) => Some((
            fields[from.at].line,
            ProblemReason::UnreadableDate { value: clip(raw) },
        )),
        Some(_) => {
            bad_amount.or_else(|| no_amount.then_some((record.line, ProblemReason::MissingAmount)))
        }
    });
    ReadRecord {
        record,
        unused,
        problem,
    }
}

/// Which split each `S`, `E` and `$` line belongs to. Most programs write `S`
/// first, some write `$` first, and either way a line goes on the last split
/// until that has one.
#[derive(Default)]
struct Splits {
    /// The record's first split began with its `S`, so every `S` begins one.
    category_first: bool,
    /// The last split has had its `S`, if only an empty one.
    has_category: bool,
}

impl Splits {
    /// The index of the split an `S` line is for.
    fn category(&mut self, splits: &mut Vec<QifSplit>) -> usize {
        self.category_first |= splits.is_empty();
        if self.category_first || self.has_category {
            splits.push(QifSplit::default());
        }
        self.has_category = true;
        splits.len() - 1
    }

    /// The index of the split an `E` or `$` line is for: the last, or a new
    /// one when the last has that field already (`taken`).
    fn open(&mut self, splits: &mut Vec<QifSplit>, taken: impl Fn(&QifSplit) -> bool) -> usize {
        if splits.last().is_none_or(taken) {
            splits.push(QifSplit::default());
            self.has_category = false;
        }
        splits.len() - 1
    }
}

/// The mark a `C` line carries: one character, or a word for it.
fn status_mark(value: &str) -> Option<char> {
    let mark = value.chars().next()?;
    let known = matches!(mark, '*' | '!' | 'c' | 'C' | 'x' | 'X' | 'r' | 'R');
    let whole = value.len() == mark.len_utf8()
        || ["cleared", "reconciled"]
            .iter()
            .any(|word| value.eq_ignore_ascii_case(word));
    (known && whole).then_some(mark)
}

/// A field QIF defines for a transaction that nothing here uses: a split's
/// percentage (`%`), the reimbursable flag (`F`), an invoice's fields (`XI`,
/// `X$` …) and a loan's (`1` to `7`).
fn is_unused_field(code: char, value: &str) -> bool {
    match code {
        '%' => true,
        'F' => value.chars().count() <= 1,
        'X' => value.starts_with(|c: char| !c.is_lowercase()),
        '1'..='7' => amount(value, None).is_ok() || is_date(value),
        _ => false,
    }
}

/// A value that should be a number and isn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NotAnAmount;

/// An amount field, exactly, in a file whose decimal mark is `mark`
/// ([`file_mark`]). `Ok(None)` for an empty value.
///
/// QIF writers use `1,234.56` almost everywhere, but European locales write
/// `1.234,56`. A value that says itself which it is ([`Says::Mark`]) is read
/// that way whatever the rest of the file does. An apostrophe groups digits,
/// as in `1'234.56`, which is how Swiss books write it.
fn amount(value: &str, mark: Option<char>) -> Result<Option<Dec>, NotAnAmount> {
    let mut cleaned = figure_of(value);
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.contains(APOSTROPHES) {
        cleaned = ungrouped(&cleaned).ok_or(NotAnAmount)?;
    }
    let mark = match says(value).ok_or(NotAnAmount)? {
        Says::Nothing => None,
        Says::Mark(own) => Some(own),
        // Not the file's mark, or none is known: it groups digits.
        Says::Unclear(separator) => mark.filter(|mark| *mark == separator),
    };
    let number = cleaned.strip_prefix('+').unwrap_or(&cleaned);
    Dec::parse_with_mark(number, mark)
        .map(Some)
        .map_err(|_| NotAnAmount)
}

/// `value` without its spaces and its dollar sign.
fn figure_of(value: &str) -> String {
    let kept = value.chars().filter(|c| !c.is_whitespace() && *c != '$');
    kept.collect()
}

/// What a number says about the decimal mark it is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    /// It has no `.` or `,`.
    Nothing,
    Mark(char),
    /// `1,234` can be a thousand or one and a bit. Its only separator.
    Unclear(char),
}

/// `None` when `value` is no number.
fn says(value: &str) -> Option<Says> {
    let figure = figure_of(value);
    let digits = figure.strip_prefix(['-', '+']).unwrap_or(&figure);
    let is_part = |c: char| c.is_ascii_digit() || c == '.' || c == ',' || APOSTROPHES.contains(&c);
    if !digits.chars().all(is_part) || !digits.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let count = |mark| digits.matches(mark).count();
    let last = match (digits.rfind('.'), digits.rfind(',')) {
        (None, None) => return Some(Says::Nothing),
        (Some(_), Some(_)) => {
            let last = if digits.rfind('.') > digits.rfind(',') {
                '.'
            } else {
                ','
            };
            return Some(Says::Mark(last));
        }
        (Some(_), None) => '.',
        (None, Some(_)) => ',',
    };
    if count(last) > 1 {
        // Only groups come more than once.
        return Some(Says::Mark(if last == '.' { ',' } else { '.' }));
    }
    let (before, after) = digits.split_once(last)?;
    let can_be_a_group = after.len() == 3
        && (1..=3).contains(&before.len())
        && !before.starts_with('0')
        && !digits.contains(APOSTROPHES);
    Some(if can_be_a_group {
        Says::Unclear(last)
    } else {
        Says::Mark(last)
    })
}

/// Can `value` be two numbers, with nothing in the file (whose decimal mark is
/// `mark`) to say which?
fn is_unclear(value: &str, mark: Option<char>) -> bool {
    mark.is_none() && matches!(says(value), Some(Says::Unclear(_)))
}

/// How many numbers must use one decimal mark for each that uses the other,
/// for it to be the file's.
const MARK_MAJORITY: usize = 3;

/// The decimal mark of the file `text`, from the numbers in its registers that
/// can be read only one way. If there are none, from the records that add up: a
/// quantity times a price is about the total, a thousand times that isn't, and
/// splits come to theirs. `None` when neither tells.
fn file_mark(text: &str) -> Option<char> {
    let mut investment = None;
    let mut marks = [0_usize; 2];
    let mut sums = [0_usize; 2];
    let mut record: Vec<(char, &str)> = Vec::new();
    for line in text.lines() {
        let line = visible(line.trim());
        let mut chars = line.chars();
        let Some(code) = chars.next() else { continue };
        if code == '^' || code == '!' {
            // One that adds up either way doesn't say which it is.
            match ['.', ','].map(|mark| adds_up(&record, mark)) {
                [true, false] => sums[0] += 1,
                [false, true] => sums[1] += 1,
                _ => {}
            }
            record.clear();
        }
        if code == '!' {
            let key: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            investment = match key.to_ascii_lowercase().as_str() {
                "!type:invst" | "!type:port" => Some(true),
                "!type:bank" | "!type:cash" | "!type:ccard" | "!type:otha" | "!type:othl" => {
                    Some(false)
                }
                _ => None,
            };
        }
        let is_figure = match investment {
            None => false,
            Some(trades) => {
                matches!(code, 'T' | 'U' | '$') || (trades && matches!(code, 'I' | 'Q' | 'O'))
            }
        };
        if !is_figure {
            continue;
        }
        let value = chars.as_str().trim();
        match says(value) {
            Some(Says::Mark('.')) => marks[0] += 1,
            Some(Says::Mark(_)) => marks[1] += 1,
            _ => {}
        }
        record.push((code, value));
    }
    let winner = |[dots, commas]: [usize; 2]| {
        if dots > 0 && dots >= commas * MARK_MAJORITY {
            Some('.')
        } else if commas > 0 && commas >= dots * MARK_MAJORITY {
            Some(',')
        } else {
            None
        }
    };
    winner(marks).or_else(|| winner(sums))
}

/// Do the figures of one record agree when they are read with `mark`? The
/// splits must come to the total, and a trade's quantity times its price must,
/// give or take its commission and 1%.
fn adds_up(fields: &[(char, &str)], mark: char) -> bool {
    let read = |value: &str| amount(value, Some(mark)).ok().flatten();
    let value = |wanted: char| {
        let found = fields.iter().find(|(code, _)| *code == wanted)?;
        read(found.1)
    };
    let agree = || -> Option<bool> {
        let total = value('T').filter(|total| !total.is_zero())?;
        let (Some(quantity), Some(price)) = (value('Q'), value('I')) else {
            let mut splits = fields.iter().filter(|(code, _)| *code == '$').peekable();
            splits.peek()?;
            let sum = splits.try_fold(Dec::zero(), |sum, split| sum.add(read(split.1)?).ok())?;
            return Some(sum == total);
        };
        let total = total.abs().ok()?;
        let commission = value('O').unwrap_or_else(Dec::zero).abs().ok()?;
        let worth = quantity.mul(price).ok()?.abs().ok()?;
        let off = worth.sub(total).ok()?.abs().ok()?.sub(commission).ok()?;
        Some(off.mul(Dec::new(100, 0)).ok()?.cmp(&total).is_le())
    };
    agree().unwrap_or(false)
}

const APOSTROPHES: [char; 2] = ['\'', '\u{2019}'];

/// `number` without the apostrophes that group its digits, or `None` when one
/// isn't between a digit and a group of three.
fn ungrouped(number: &str) -> Option<String> {
    let groups: Vec<&str> = number.split(APOSTROPHES).collect();
    let last = groups.len() - 1;
    if !groups[0].ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    groups
        .iter()
        .enumerate()
        .skip(1)
        .all(|(at, group)| {
            let digits = group.bytes().take_while(u8::is_ascii_digit).count();
            digits == 3 && (at == last || group.len() == 3)
        })
        .then(|| groups.concat())
}

/// `value`, cut short for an error message.
fn clip(value: &str) -> String {
    clip_to(value, QUOTE_LIMIT)
}

fn clip_to(value: &str, limit: usize) -> String {
    match value.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_string(),
    }
}

/// The record at `span` as a problem quotes it: its lines, trimmed.
fn record_text(text: &str, span: Range<usize>) -> String {
    let record = text.get(span).unwrap_or_default();
    let lines: Vec<&str> = record.lines().map(str::trim).collect();
    clip_to(&lines.join("\n"), RECORD_QUOTE_LIMIT)
}

// ---------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------

/// Which of a date's first two numbers is the month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrder {
    MonthFirst,
    DayFirst,
}

/// One date's numbers before the file's order is known.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DateParts {
    first: u32,
    second: u32,
    third: u32,
    /// `1998-01-05`: the year leads, and the order question does not arise.
    year_first: bool,
    /// The last number had four digits (or the first, when `year_first`).
    long_year: bool,
    /// The separators, in order, with padding spaces dropped. `None` for
    /// `19980105`, which has none.
    separators: Option<[char; 2]>,
}

/// Split a QIF date into its three numbers.
///
/// Separators are any of `/ - . '`; spaces are padding (Quicken writes
/// `1/ 5'98`). Eight digits with no separator are a year, a month and a day,
/// if the first four can be a year. Anything else, a count of numbers other
/// than three, or a year of three digits is not a date.
fn date_parts(raw: &str) -> Option<DateParts> {
    let mut runs: Vec<&str> = Vec::with_capacity(3);
    let mut separators: Vec<char> = Vec::with_capacity(2);
    let mut start: Option<usize> = None;
    for (at, c) in raw.char_indices() {
        if c.is_ascii_digit() {
            start.get_or_insert(at);
            continue;
        }
        if let Some(from) = start.take() {
            runs.push(&raw[from..at]);
        }
        match c {
            ' ' => {}
            '/' | '-' | '.' | '\'' => separators.push(c),
            _ => return None,
        }
    }
    if let Some(from) = start {
        runs.push(&raw[from..]);
    }
    let number = |run: &str| run.parse::<u32>().ok();
    if let ([run], []) = (&runs[..], &separators[..])
        && run.len() == 8
        && (run.starts_with("19") || run.starts_with("20"))
    {
        return Some(DateParts {
            first: number(&run[..4])?,
            second: number(&run[4..6])?,
            third: number(&run[6..])?,
            year_first: true,
            long_year: true,
            separators: None,
        });
    }
    let [a, b, c] = runs[..] else { return None };
    let [s1, s2] = separators[..] else {
        return None;
    };
    if [a, b, c].iter().any(|run| run.len() > 4 || run.len() == 3) {
        return None;
    }
    let year_first = a.len() == 4;
    Some(DateParts {
        first: number(a)?,
        second: number(b)?,
        third: number(c)?,
        year_first,
        long_year: year_first || c.len() == 4,
        separators: Some([s1, s2]),
    })
}

/// A year, a month and a day.
type Ymd = (u32, u32, u32);

impl DateParts {
    /// The date under `order`, when that is a real calendar date.
    fn read(&self, order: DateOrder) -> Option<Ymd> {
        let (year, month, day) = if self.year_first {
            (self.first, self.second, self.third)
        } else {
            match order {
                DateOrder::MonthFirst => (self.third, self.first, self.second),
                DateOrder::DayFirst => (self.third, self.second, self.first),
            }
        };
        // A two-digit year uses hledger's (and chrono's) window: 69–99 is the
        // twentieth century, 00–68 the twenty-first. But nobody has books from
        // decades ahead: in 2026, `55` is 1955. Quicken's `'` separator marks
        // years from 2000, but others write it before every year.
        let year = if self.long_year {
            year
        } else if year < 69 && 2000 + year <= *THIS_YEAR + YEARS_AHEAD {
            2000 + year
        } else {
            1900 + year
        };
        ((1..=12).contains(&month) && (1..=days_in(year, month)).contains(&day))
            .then_some((year, month, day))
    }
}

/// How many years ahead of today a two-digit year may be: a loan's payments, but
/// not a birthday.
const YEARS_AHEAD: u32 = 20;

static THIS_YEAR: LazyLock<u32> = LazyLock::new(|| {
    let today = crate::assert_rules::today_utc();
    today
        .get(..4)
        .and_then(|year| year.parse().ok())
        .unwrap_or(2026)
});

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Is `raw` a real date, in either order?
fn is_date(raw: &str) -> bool {
    date_parts(raw).is_some_and(|parts| {
        [DateOrder::MonthFirst, DateOrder::DayFirst]
            .into_iter()
            .any(|order| parts.read(order).is_some())
    })
}

/// `raw` as `YYYY-MM-DD` when it is a real date in `order`.
#[must_use]
pub fn date_in(raw: &str, order: DateOrder) -> Option<String> {
    date_parts(raw)?.read(order).map(iso)
}

fn iso((year, month, day): Ymd) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// The whole file's dates, read under one order.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedDates {
    /// `YYYY-MM-DD`, one per input, in input order. `None` for one that is no
    /// date in [`ResolvedDates::order`].
    pub iso: Vec<Option<String>>,
    pub guess: DateFormatGuess,
    pub order: DateOrder,
}

/// Read every date in a file under the one order that fits nearly all of them.
///
/// `dates` pairs each raw `D` value with its line, for error messages. When
/// month-first and day-first both read every date, month-first wins unless
/// day-first keeps more consecutive dates in order (registers are almost
/// always sorted by date), and the guess is flagged ambiguous either way.
///
/// # Errors
///
/// [`QifError::InconsistentDates`] when neither order fits nearly all of them:
/// picking one would misread the dates that fit both.
pub fn resolve_dates(dates: &[(&str, usize)]) -> Result<ResolvedDates, QifError> {
    let parts: Vec<Option<DateParts>> = dates.iter().map(|(raw, _)| date_parts(raw)).collect();
    let read = |order: DateOrder| -> Vec<Option<Ymd>> {
        parts
            .iter()
            .map(|part| part.as_ref().and_then(|part| part.read(order)))
            .collect()
    };
    let month_first = read(DateOrder::MonthFirst);
    let day_first = read(DateOrder::DayFirst);
    let pairs = || month_first.iter().zip(&day_first);
    let month_only = pairs().filter(|(m, d)| m.is_some() && d.is_none()).count();
    let day_only = pairs().filter(|(m, d)| m.is_none() && d.is_some()).count();
    if month_only.min(day_only) * DATE_ORDER_MAJORITY > month_only.max(day_only) {
        // Name the first date month-first cannot read: that is the reading
        // most QIF writers use, so it is the likeliest culprit.
        let at = pairs()
            .position(|(m, d)| m.is_none() && d.is_some())
            .unwrap_or(0);
        let (raw, line) = dates.get(at).copied().unwrap_or(("", 0));
        return Err(QifError::InconsistentDates {
            line,
            value: clip(raw),
        });
    }

    let ambiguous = month_only == 0 && day_only == 0 && month_first != day_first;
    let order = if day_only > month_only
        || (ambiguous && in_order_count(&day_first) > in_order_count(&month_first))
    {
        DateOrder::DayFirst
    } else {
        DateOrder::MonthFirst
    };
    let iso = match order {
        DateOrder::MonthFirst => &month_first,
        DateOrder::DayFirst => &day_first,
    }
    .iter()
    .map(|date| date.map(iso))
    .collect();
    let known = || parts.iter().flatten();
    Ok(ResolvedDates {
        iso,
        guess: DateFormatGuess {
            format: known()
                .find(|part| !part.year_first)
                .or_else(|| known().next())
                .map_or_else(|| "%Y-%m-%d".to_string(), |part| format_of(part, order)),
            confidence: if ambiguous { 0.5 } else { 1.0 },
            ambiguous,
        },
        order,
    })
}

/// How many dates are on or after the one before them.
fn in_order_count(dates: &[Option<Ymd>]) -> usize {
    dates.windows(2).filter(|pair| pair[0] <= pair[1]).count()
}

/// A `date-format`-style description of how `part` was read, e.g. `%m/%d'%y`.
fn format_of(part: &DateParts, order: DateOrder) -> String {
    let year = if part.long_year { "%Y" } else { "%y" };
    let (a, b, c) = if part.year_first {
        (year, "%m", "%d")
    } else {
        match order {
            DateOrder::MonthFirst => ("%m", "%d", year),
            DateOrder::DayFirst => ("%d", "%m", year),
        }
    };
    match part.separators {
        Some([s1, s2]) => format!("{a}{s1}{b}{s2}{c}"),
        None => format!("{a}{b}{c}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(text: &str) -> Dec {
        Dec::parse(text, '.').expect("test literal parses")
    }

    #[test]
    fn a_single_account_bank_file_parses() {
        let file = parse(
            b"!Type:Bank\nD01/05/2026\nT-42.50\nPCorner Grocer\nMWeekly shop\nN1001\nC*\nLFood:Groceries/Household\n^\n",
        )
        .expect("parses");
        assert_eq!(file.registers.len(), 1);
        let register = &file.registers[0];
        assert_eq!(register.kind, RegisterKind::Bank);
        assert_eq!(register.account, None);
        let record = &register.records[0];
        assert_eq!(record.line, 2);
        assert_eq!(record.date.as_deref(), Some("01/05/2026"));
        assert_eq!(record.amount, Some(dec("-42.50")));
        assert_eq!(record.payee.as_deref(), Some("Corner Grocer"));
        assert_eq!(record.memo.as_deref(), Some("Weekly shop"));
        assert_eq!(record.number.as_deref(), Some("1001"));
        assert_eq!(record.status, Some('*'));
        assert_eq!(record.category.as_deref(), Some("Food:Groceries/Household"));
    }

    #[test]
    fn splits_pair_category_memo_and_amount() {
        let file = parse(
            b"!Type:Bank\nD1/5/26\nT-100.00\nSFood\nEbread\n$-60.00\nS[Savings]\n$-40.00\n^\n",
        )
        .expect("parses");
        let splits = &file.registers[0].records[0].splits;
        assert_eq!(splits.len(), 2);
        assert_eq!(splits[0].category.as_deref(), Some("Food"));
        assert_eq!(splits[0].memo.as_deref(), Some("bread"));
        assert_eq!(splits[0].amount, Some(dec("-60")));
        assert_eq!(splits[1].category.as_deref(), Some("[Savings]"));
        assert_eq!(splits[1].memo, None);
        assert_eq!(splits[1].amount, Some(dec("-40")));
    }

    #[test]
    fn an_account_record_names_the_register_that_follows() {
        let file = parse(
            b"!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT1\n^\n!Account\nNVisa\nTCCard\n^\n!Type:CCard\nD1/6/26\nT-2\n^\n",
        )
        .expect("parses");
        let names: Vec<_> = file
            .registers
            .iter()
            .map(|r| r.account.as_ref().map(|a| a.name.clone()))
            .collect();
        assert_eq!(
            names,
            vec![Some("Checking".to_string()), Some("Visa".to_string())]
        );
        assert_eq!(file.registers[1].kind, RegisterKind::CreditCard);
    }

    #[test]
    fn an_autoswitch_list_does_not_choose_the_register_account() {
        let file = parse(
            b"!Option:AutoSwitch\n!Account\nNChecking\nTBank\n^\nNSavings\nTBank\n^\n!Clear:AutoSwitch\n!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT1\n^\n",
        )
        .expect("parses");
        assert_eq!(file.accounts.len(), 2, "the repeated Checking is kept once");
        assert_eq!(
            file.registers[0].account.as_ref().map(|a| a.name.as_str()),
            Some("Checking")
        );
    }

    #[test]
    fn repeated_category_and_class_lists_are_kept_once() {
        let file = parse(
            b"!Type:Cat\nNFood\nE\n^\nNSalary\nI\n^\n!Type:Class\nNHousehold\n^\n!Type:Cat\nNFood\nE\n^\n!Type:Class\nNHousehold\n^\n",
        )
        .expect("parses");
        assert_eq!(file.categories.len(), 2);
        assert!(file.categories[1].income);
        assert_eq!(file.classes.len(), 1);
    }

    #[test]
    fn investment_fields_are_read_in_an_investment_register() {
        let file = parse(
            b"!Type:Invst\nD1/5/26\nNBuyX\nYACME\nI15.00\nQ10\nO4.95\nT154.95\nL[Checking]\n$154.95\n^\n",
        )
        .expect("parses");
        let record = &file.registers[0].records[0];
        assert_eq!(record.action.as_deref(), Some("BuyX"));
        assert_eq!(record.number, None);
        assert_eq!(record.security.as_deref(), Some("ACME"));
        assert_eq!(record.price, Some(dec("15")));
        assert_eq!(record.quantity, Some(dec("10")));
        assert_eq!(record.commission, Some(dec("4.95")));
        assert_eq!(record.transfer_amount, Some(dec("154.95")));
        assert!(record.splits.is_empty());
    }

    #[test]
    fn unknown_sections_are_skipped_and_named() {
        let file = parse(b"!Type:Memorized\nPNetflix\nT-9.99\n^\n!Type:Bank\nD1/5/26\nT1\n^\n")
            .expect("parses");
        assert_eq!(file.registers[0].records.len(), 1);
        assert_eq!(file.skipped_sections, vec!["!Type:Memorized".to_string()]);
        assert_eq!(
            ignored(&file),
            [
                ("!Type:Memorized", 'P', vec![2]),
                ("!Type:Memorized", 'T', vec![3])
            ]
        );
    }

    #[test]
    fn a_missing_final_caret_still_ends_the_record() {
        let file = parse(b"!Type:Bank\nD1/5/26\nT1\n!Type:Cat\nNFood\n^\n").expect("parses");
        assert_eq!(file.registers[0].records.len(), 1);
        assert_eq!(file.categories.len(), 1);
    }

    #[test]
    fn crlf_bom_and_windows_1252_are_read() {
        let mut bytes =
            b"\xEF\xBB\xBF!Type:Bank\r\nD1/5/26\r\nT1\r\nPCaf\xC3\xA9\r\n^\r\n".to_vec();
        let file = parse(&bytes).expect("utf-8 parses");
        assert_eq!(file.registers[0].records[0].payee.as_deref(), Some("Café"));
        bytes = b"!Type:Bank\r\nD1/5/26\r\nT1\r\nPCaf\xE9\r\n^\r\n".to_vec();
        let file = parse(&bytes).expect("1252 parses");
        assert_eq!(file.registers[0].records[0].payee.as_deref(), Some("Café"));
    }

    #[test]
    fn refusals() {
        assert_eq!(parse(b""), Err(QifError::Empty));
        assert_eq!(parse(b"Date,Amount\n1/5/26,1\n"), Err(QifError::NotQif));
        let big = vec![b' '; MAX_INPUT_BYTES + 1];
        assert!(matches!(parse(&big), Err(QifError::TooLarge { .. })));
    }

    #[test]
    fn amounts_in_either_locale() {
        let read = |value: &str| amount(value, Some('.')).expect("reads").expect("present");
        assert_eq!(read("1,234.56"), dec("1234.56"));
        assert_eq!(read("-1.234,56"), dec("-1234.56"));
        assert_eq!(read("12,5"), dec("12.5"));
        assert_eq!(read("1,234"), dec("1234"));
        assert_eq!(read("$ 12.00"), dec("12"));
        assert_eq!(read("+3"), dec("3"));
        assert_eq!(read("1'234.56"), dec("1234.56"));
        assert_eq!(read("-1\u{2019}234\u{2019}567,80"), dec("-1234567.80"));
        assert_eq!(amount("", None), Ok(None));
        for bad in [
            "1e5",
            "-",
            "1O.00",
            "1'0.00",
            "'100",
            "1'2345",
            "1'000.0'000",
            "99999999999999999999999999999999999999999",
        ] {
            assert_eq!(amount(bad, None), Err(NotAnAmount), "{bad}");
        }
    }

    /// Each record's total, and each trade's quantity.
    fn numbers(text: &str) -> Vec<String> {
        let file = read(text);
        let records = file.registers.iter().flat_map(|r| &r.records);
        records
            .flat_map(|record| [record.amount, record.quantity])
            .flatten()
            .map(|number| crate::edit::render_dec(number, '.'))
            .collect()
    }

    fn reasons(text: &str) -> Vec<String> {
        let problems = read(text).problems;
        problems.iter().map(|p| p.reason.to_string()).collect()
    }

    #[test]
    fn the_decimal_mark_is_the_files() {
        // Three digits after the only mark, beside numbers that say what it is.
        let commas =
            "!Type:Bank\nD5/1/26\nT-1.234,56\n^\nD6/1/26\nT-1.234\n^\nD7/1/26\nT2,125\n^\n";
        assert_eq!(numbers(commas), ["-1234.56", "-1234", "2.125"]);
        let dots = "!Type:Bank\nD1/5/26\nT-1,234.56\n^\nD1/6/26\nT-1,234\n^\nD1/7/26\nT2.125\n^\n";
        assert_eq!(numbers(dots), ["-1234.56", "-1234", "2.125"]);
        // Nothing but a number under one.
        assert_eq!(
            numbers("!Type:Invst\nD5/1/26\nNBuy\nYACME\nQ0,125\nI80\nT10\n^\n"),
            ["10", "0.125"]
        );
    }

    #[test]
    fn a_trade_tells_what_a_comma_is_when_nothing_else_does() {
        let trade = |quantity: &str, total: &str| {
            format!("!Type:Invst\nD5/1/26\nNBuy\nYACME\nQ{quantity}\nI100\nO9\nT{total}\n^\n")
        };
        assert_eq!(numbers(&trade("1,250", "134")), ["134", "1.250"]);
        assert_eq!(numbers(&trade("1,250", "125009")), ["125009", "1250"]);
        // A total no reading comes near.
        assert_eq!(reasons(&trade("1,250", "7")).len(), 1);
    }

    #[test]
    fn a_number_that_could_be_two_is_asked_about() {
        for unclear in ["-1,234", "1.234"] {
            let text = format!("!Type:Bank\nD5/1/26\nT{unclear}\n^\n");
            let file = read(&text);
            let value = unclear.to_string();
            assert_eq!(file.registers[0].records, []);
            assert_eq!(
                file.problems[0].reason,
                ProblemReason::UnclearAmount { value }
            );
            let fix = RecordFix {
                line: 3,
                amount: Some("1.234".to_string()),
                ..RecordFix::default()
            };
            let fixed = parse_with(text.as_bytes(), &[fix]).expect("parses");
            assert_eq!(fixed.problems, []);
            assert_eq!(fixed.registers[0].records[0].amount, Some(dec("1.234")));
        }
        // An answer has a `.` even when the file has commas.
        let text = "!Type:Bank\nD5/1/26\nT1,50\n^\nD5/1/26\nTx\n^\n";
        let fix = RecordFix {
            line: 6,
            amount: Some("1.234".to_string()),
            ..RecordFix::default()
        };
        let fixed = parse_with(text.as_bytes(), &[fix]).expect("parses");
        assert_eq!(fixed.registers[0].records[1].amount, Some(dec("1.234")));
    }

    /// Quicken writes the total twice, as `U` and as `T`.
    #[test]
    fn one_correction_settles_a_total_written_twice() {
        for totals in ["U-1,234\nT-1,234\n", "T-1,234\nU-1,234\n"] {
            let text = format!("!Type:Bank\nD5/1/26\n{totals}PShop\n^\n");
            let [problem] = &read(&text).problems[..] else {
                panic!("{totals}")
            };
            assert_eq!(problem.reason.fixable(), Some(FixablePart::Amount));
            let fix = RecordFix {
                line: problem.line,
                amount: Some("-1234".to_string()),
                ..RecordFix::default()
            };
            let fixed = parse_with(text.as_bytes(), &[fix]).expect("parses");
            assert_eq!(fixed.problems, [], "{totals}");
            assert_eq!(fixed.registers[0].records[0].amount, Some(dec("-1234")));
        }
        // Two that differ are two.
        let text = "!Type:Bank\nD5/1/26\nU-1,234\nT-1,235\n^\n";
        assert_eq!(reasons(text), ["2 amounts can't be read"]);
    }

    #[test]
    fn splits_tell_what_a_comma_is_when_nothing_else_does() {
        let text = "!Type:Bank\nD5/1/26\nT-1,234\nSFood\n$-1,000\nSHome\n$-234\n^\n";
        assert_eq!(numbers(text), ["-1234"]);
        // These come to their total either way, so they say nothing.
        let either = "D6/1/26\nT-3,000\nSFood\n$-1,000\nSHome\n$-2,000\n^\n";
        assert_eq!(numbers(&format!("{text}{either}")), ["-1234", "-3000"]);
    }

    #[test]
    fn one_correction_never_stands_in_for_two_amounts() {
        let text = "!Type:Bank\nD1/5/26\nT-30.00\nSFood\n$-1O.00\nSHome\n$-2O.00\n^\n";
        let fix = RecordFix {
            line: 5,
            amount: Some("-10".to_string()),
            ..RecordFix::default()
        };
        let file = parse_with(text.as_bytes(), &[fix]).expect("parses");
        assert_eq!(file.registers[0].records, []);
        let [problem] = &file.problems[..] else {
            panic!("{:?}", file.problems)
        };
        assert_eq!(problem.line, 5);
        assert_eq!(problem.reason.to_string(), "2 amounts can't be read");
        assert_eq!(problem.reason.fixable(), None);
    }

    #[test]
    fn two_records_with_no_mark_between_them_are_a_problem() {
        let said = |fields: &str| reasons(&format!("!Type:Bank\n{fields}^\n"));
        let dates = [
            "two dates, \"1/15/26\" and \"1/16/26\": they look like two transactions run together",
        ];
        let first = "D1/15/26\nT10\nPOne\nLFood\n";
        assert_eq!(said(&format!("{first}D1/16/26\nT20\nPTwo\nLFood\n")), dates);
        // Below a note, where any other line would be more of it.
        assert_eq!(said("D1/15/26\nT10\nMOne\nD1/16/26\nT20\nMTwo\n"), dates);
        assert_eq!(
            said("D1/15/26\nT10\nPOne\nT20\n"),
            ["two amounts, \"10\" and \"20\": they look like two transactions run together"]
        );
        assert_eq!(
            said("D1/15/26\nT10\nT10\nPOne\nLFood\nT20\nPTwo\nLHome\n"),
            ["two amounts, \"10\" and \"20\": they look like two transactions run together"]
        );
        // The same day and the same amount.
        assert_eq!(said(&format!("{first}{first}")).len(), 1);

        // One transaction that says something twice, or in a note.
        for fine in [
            format!("{first}T10.00\n"),
            format!("{first}U10\n"),
            format!("{first}D1/15/26\n"),
            format!("{first}MGift\nT20\n"),
            format!("{first}MGift\nDinner\n"),
        ] {
            assert_eq!(said(&fine), [""; 0], "{fine}");
        }
        let file = read(&format!("!Type:Bank\n{first}D1/16/26\nT20\n^\n"));
        assert_eq!(file.problems[0].amount, None, "the amount of which?");
        assert_eq!(file.problems[0].line, 6);
    }

    #[test]
    fn a_split_may_start_with_its_amount() {
        for fields in [
            "$-10\nSFood\nEbread\n$-20\nSHome\nEsoap\n",
            "$-10\nEbread\nSFood\n$-20\nEsoap\nSHome\n",
            "Ebread\n$-10\nSFood\nEsoap\n$-20\nSHome\n",
            "SFood\nEbread\n$-10\nSHome\nEsoap\n$-20\n",
        ] {
            let (record, _) = bank(&format!("D1/5/26\nT-30\n{fields}"));
            let splits: Vec<_> = record
                .splits
                .iter()
                .map(|s| (s.category.as_deref(), s.memo.as_deref(), s.amount))
                .collect();
            assert_eq!(
                splits,
                [
                    (Some("Food"), Some("bread"), Some(dec("-10"))),
                    (Some("Home"), Some("soap"), Some(dec("-20"))),
                ],
                "{fields}"
            );
        }
        // One with an empty category keeps its amount.
        let (record, _) = bank("D1/5/26\nT-3\nSFood\n$-1\nS\n$-1\nSHome\n$-1\n");
        let named = record.splits.iter().map(|s| s.category.as_deref());
        assert_eq!(
            named.collect::<Vec<_>>(),
            [Some("Food"), None, Some("Home")]
        );
    }

    #[test]
    fn a_file_whose_lines_end_in_a_carriage_return_is_read() {
        let old = b"!Type:Bank\rD1/5/26\rT1\rPStore\r^\rDnever\rT2\r^\r";
        assert!(sniff(old));
        let file = parse(old).expect("parses");
        let record = &file.registers[0].records[0];
        assert_eq!((record.line, record.payee.as_deref()), (2, Some("Store")));
        assert_eq!(file.problems[0].line, 6);
    }

    #[test]
    fn a_year_is_not_decades_ahead_and_has_two_or_four_digits() {
        let dates = resolve(&["1/ 5'55", "1/5/30", "1/5' 4", "1/5/68"]).expect("reads");
        assert_eq!(
            iso(&dates),
            ["1955-01-05", "2030-01-05", "2004-01-05", "1968-01-05"]
        );
        for bad in ["1/15/100", "100-1-15", "1/5/026"] {
            assert!(!is_date(bad), "{bad}");
        }
    }

    #[test]
    fn detection() {
        assert!(sniff(b"!Type:Bank\nD1/5/26\n"));
        assert!(sniff(b"\xEF\xBB\xBF\n  !Account\n"));
        assert!(sniff(b"!Option:AutoSwitch\n"));
        assert!(!sniff(b"Date,Description,Amount\n"));
        assert!(!sniff(b"OFXHEADER:100\n"));
        assert!(has_qif_extension("Export.QIF"));
        assert!(has_qif_extension("x.qmtf"));
        assert!(!has_qif_extension("x.csv"));
        assert!(!has_qif_extension("qif"));
    }

    fn resolve(raw: &[&str]) -> Result<ResolvedDates, QifError> {
        let dates: Vec<(&str, usize)> = raw.iter().map(|value| (*value, 1)).collect();
        resolve_dates(&dates)
    }

    fn iso(dates: &ResolvedDates) -> Vec<&str> {
        let read = dates.iso.iter();
        read.map(|date| date.as_deref().unwrap_or("-")).collect()
    }

    #[test]
    fn month_first_wins_when_a_day_is_above_twelve() {
        let dates = resolve(&["1/5/2026", "1/17/2026"]).expect("reads");
        assert_eq!(iso(&dates), vec!["2026-01-05", "2026-01-17"]);
        assert_eq!(dates.order, DateOrder::MonthFirst);
        assert!(!dates.guess.ambiguous);
        assert_eq!(dates.guess.format, "%m/%d/%Y");
    }

    #[test]
    fn day_first_wins_when_the_first_number_is_above_twelve() {
        let dates = resolve(&["5.1.98", "17.1.98"]).expect("reads");
        assert_eq!(iso(&dates), vec!["1998-01-05", "1998-01-17"]);
        assert_eq!(dates.order, DateOrder::DayFirst);
        assert!(!dates.guess.ambiguous);
        assert_eq!(dates.guess.format, "%d.%m.%y");
    }

    #[test]
    fn quicken_apostrophe_years_and_padding() {
        let dates = resolve(&["1/ 5'98", "12/31'04", "2/29'24"]).expect("reads");
        assert_eq!(iso(&dates), vec!["1998-01-05", "2004-12-31", "2024-02-29"]);
        assert_eq!(dates.guess.format, "%m/%d'%y");
    }

    #[test]
    fn iso_dates_need_no_order() {
        let dates = resolve(&["2026-01-05", "2026-02-01"]).expect("reads");
        assert_eq!(iso(&dates), vec!["2026-01-05", "2026-02-01"]);
        assert!(!dates.guess.ambiguous);
    }

    #[test]
    fn small_days_are_ambiguous_and_the_sorted_reading_is_preferred() {
        // Month-first reads Jan 2, Feb 1, Mar 1 (sorted). Day-first reads
        // Feb 1, Jan 2, Jan 3: out of order.
        let dates = resolve(&["01/02/2026", "02/01/2026", "03/01/2026"]).expect("reads");
        assert!(dates.guess.ambiguous);
        assert_eq!(dates.order, DateOrder::MonthFirst);
        // Here day-first is the sorted one.
        let dates = resolve(&["02/01/2026", "01/02/2026", "01/03/2026"]).expect("reads");
        assert!(dates.guess.ambiguous);
        assert_eq!(dates.order, DateOrder::DayFirst);
        assert_eq!(iso(&dates), vec!["2026-01-02", "2026-02-01", "2026-03-01"]);
    }

    #[test]
    fn identical_readings_are_not_ambiguous() {
        let dates = resolve(&["3/3/2026"]).expect("reads");
        assert!(!dates.guess.ambiguous);
    }

    #[test]
    fn a_few_dates_in_the_other_order_are_left_out() {
        let dates =
            resolve(&["1/13/26", "1/14/26", "1/15/26", "2/3/26", "16/1/26"]).expect("reads");
        assert_eq!(
            iso(&dates),
            ["2026-01-13", "2026-01-14", "2026-01-15", "2026-02-03", "-"]
        );
        assert!(!dates.guess.ambiguous);
    }

    #[test]
    fn dates_that_contradict_each_other_are_refused() {
        // `2/3/26` could be either, and nothing says which.
        assert_eq!(
            resolve(&["1/13/26", "2/3/26", "14/1/26"]),
            Err(QifError::InconsistentDates {
                line: 1,
                value: "14/1/26".to_string()
            })
        );
    }

    #[test]
    fn what_is_and_is_not_a_date() {
        for good in ["1/ 5'98", "20190711", "1998-1-5", "29.2.2024"] {
            assert!(is_date(good), "{good}");
        }
        for bad in [
            "yesterday",
            "13/32/19",
            "2/30/2026",
            "1/2/3/4",
            "20191332",
            "07112019",
            "1/5",
            "",
        ] {
            assert!(!is_date(bad), "{bad}");
        }
        let dates = resolve(&["20190711"]).expect("reads");
        assert_eq!(iso(&dates), ["2019-07-11"]);
        assert_eq!(dates.guess.format, "%Y%m%d");
    }

    // -----------------------------------------------------------------------
    // Problems, ignored lines and notes
    // -----------------------------------------------------------------------

    fn read(text: &str) -> QifFile {
        parse(text.as_bytes()).expect("parses")
    }

    fn ignored(file: &QifFile) -> Vec<(&str, char, Vec<usize>)> {
        let lines = file.ignored.iter();
        lines
            .map(|i| (i.section.as_str(), i.code, i.lines.clone()))
            .collect()
    }

    /// The one record of a bank register holding `fields`, and the lines it
    /// ignored.
    fn bank(fields: &str) -> (QifRecord, Vec<String>) {
        let file = read(&format!("!Type:Bank\n{fields}^\n"));
        assert_eq!(file.problems, [], "{fields}");
        let record = file.registers[0].records[0].clone();
        let lines: Vec<&str> = file.text.lines().collect();
        let ignored = file.ignored.iter().flat_map(|i| &i.lines);
        (
            record,
            ignored.map(|at| lines[at - 1].to_string()).collect(),
        )
    }

    #[test]
    fn one_bad_record_of_each_kind_leaves_the_rest() {
        let good = "D1/13/26\nT-1\nPGood\n^\n";
        for (fields, line, reason) in [
            ("T-41.10\nPNo date\n", 5, ProblemReason::MissingDate),
            (
                "PStore\nD13/32/19\nT-12\n",
                6,
                ProblemReason::UnreadableDate {
                    value: "13/32/19".to_string(),
                },
            ),
            ("D7/2/19\nPNo amount\n", 5, ProblemReason::MissingAmount),
            (
                "D7/2/19\nT1O.00\n",
                6,
                ProblemReason::UnreadableAmount {
                    value: "1O.00".to_string(),
                },
            ),
            (
                "D7/2/19\nT10.00\nSFood\n$1O.00\n",
                8,
                ProblemReason::UnreadableAmount {
                    value: "1O.00".to_string(),
                },
            ),
        ] {
            let file = read(&format!(
                "!Account\nNVisa\n^\n!Type:CCard\n{fields}^\n{good}{good}"
            ));
            assert_eq!(file.registers[0].records.len(), 2, "{fields}");
            let [problem] = &file.problems[..] else {
                panic!("{fields}: {:?}", file.problems);
            };
            assert_eq!((problem.line, &problem.reason), (line, &reason), "{fields}");
            assert_eq!(problem.account.as_deref(), Some("Visa"));
            assert_eq!(problem.text, fields.trim_end(), "the record as written");
        }
    }

    #[test]
    fn a_problem_says_what_leaving_it_out_changes() {
        let file = read("!Type:Bank\nT-41.10\nCX\n^\nT1\nC*\n^\n");
        let said: Vec<_> = file
            .problems
            .iter()
            .map(|p| (p.amount, p.reconciled))
            .collect();
        assert_eq!(said, [(Some(dec("-41.10")), true), (Some(dec("1")), false)]);
    }

    #[test]
    fn a_long_record_is_cut_short() {
        let file = read(&format!("!Type:Bank\nT1\nM{}\n^\n", "é".repeat(5000)));
        let text = &file.problems[0].text;
        assert_eq!(text.chars().count(), RECORD_QUOTE_LIMIT + 1);
        assert!(text.ends_with('…'));
    }

    /// Every way a note has been seen to go missing.
    #[test]
    fn no_shape_of_note_is_lost() {
        let base = "D1/5/26\nT-1\nN7\nPStore\n";
        for (shape, memo, more) in [
            ("MGift for Ann\n", Some("Gift for Ann"), vec![]),
            ("mGift for Ann\n", None, vec!["Gift for Ann"]),
            ("\u{feff}MGift\n", None, vec!["Gift"]),
            ("\u{200b}\u{a0} MGift\n", None, vec!["Gift"]),
            ("\u{1}MGift\n", None, vec!["Gift"]),
            ("MGift\nMfor Ann\n", Some("Gift"), vec!["for Ann"]),
            // Said twice, kept once.
            ("MGift\nMGift\n", Some("Gift"), vec![]),
            // A second line that is no field, one that starts like a field
            // already filled, and one whose value isn't what the code needs.
            ("MGift\nand card\n", Some("Gift"), vec!["and card"]),
            ("MGift\nPaid by Bob\n", Some("Gift"), vec!["Paid by Bob"]),
            ("MGift\nTom chose it\n", Some("Gift"), vec!["Tom chose it"]),
            ("MGift\nCoffee\n", Some("Gift"), vec!["Coffee"]),
            ("MGift\nNice card\n", Some("Gift"), vec!["Nice card"]),
            ("MGift\nSent by post\n", Some("Gift"), vec!["Sent by post"]),
            ("MGift\nEarly\n", Some("Gift"), vec!["Early"]),
            (
                "MGift\n$20 with card\n",
                Some("Gift"),
                vec!["$20 with card"],
            ),
            ("MGift\n!Important\n", Some("Gift"), vec!["!Important"]),
            ("MGift\n3 of us\n", Some("Gift"), vec!["3 of us"]),
            ("MGift\n\nand card\n", Some("Gift"), vec!["and card"]),
            // The category that follows shows `Lunch …` was none.
            ("MGift\nLunch too\n", Some("Gift"), vec!["Lunch too"]),
            (
                "MGift\nLunch too\nwith Ann\nTom came\n",
                Some("Gift"),
                vec!["Lunch too", "with Ann", "Tom came"],
            ),
            // The sixth line of the address block is a message.
            (
                "MGift\nAAnn\nA1 Pine St\nA\nA\nA\nAThank you\n",
                Some("Gift"),
                vec!["Thank you"],
            ),
        ] {
            let (record, _) = bank(&format!("{base}{shape}LFood\n"));
            assert_eq!(record.memo.as_deref(), memo, "{shape:?}");
            assert_eq!(record.more_notes, more, "{shape:?}");
            // And nothing else is changed by it.
            assert_eq!(
                (
                    record.payee.as_deref(),
                    record.number.as_deref(),
                    record.category.as_deref(),
                    record.amount,
                    record.splits.len()
                ),
                (Some("Store"), Some("7"), Some("Food"), Some(dec("-1")), 0),
                "{shape:?}"
            );
        }
    }

    #[test]
    fn a_split_keeps_all_of_its_note() {
        let (record, ignored) =
            bank("D1/5/26\nT-10\nMWhole\nSFood\nEBread\nand milk\n$-6\n%60\nSHome\n$-4\n%40\n");
        let notes: Vec<_> = record
            .splits
            .iter()
            .map(|split| (split.memo.as_deref(), split.more_notes.clone()))
            .collect();
        assert_eq!(
            notes,
            [
                (Some("Bread"), vec!["and milk".to_string()]),
                (None, vec![])
            ]
        );
        assert_eq!(ignored, ["%60", "%40"]);
    }

    #[test]
    fn a_line_nothing_reads_is_counted_with_its_code() {
        let file = read(
            "stray\n!Type:Cat\nNFood\nE\nB100\n^\nDno name\n^\n\
             !Type:Bank\nD1/5/26\nT1\nU2\nPStore\nKwhat\nAAnn\nA\nF\nXI3\n1 5\nLOld\nLFood\nN1\nN2\nCq\n^\n",
        );
        assert_eq!(file.problems, []);
        assert_eq!(
            ignored(&file),
            [
                ("", 's', vec![1]),
                ("!Type:Cat", 'B', vec![5]),
                ("!Type:Cat", 'D', vec![7]),
                ("!Type:Bank", 'A', vec![15]),
                ("!Type:Bank", 'F', vec![17]),
                ("!Type:Bank", 'X', vec![18]),
                ("!Type:Bank", '1', vec![19]),
                ("!Type:Bank", 'K', vec![14]),
                ("!Type:Bank", 'L', vec![20]),
                ("!Type:Bank", 'N', vec![22]),
                ("!Type:Bank", 'C', vec![24]),
                ("!Type:Bank", 'U', vec![12]),
            ]
        );
        let k = file
            .ignored
            .iter()
            .find(|i| i.code == 'K')
            .expect("counted");
        assert_eq!(k.example, "Kwhat");
        // The later of two lines is the one read, as it always was.
        let record = &file.registers[0].records[0];
        assert_eq!(record.category.as_deref(), Some("Food"));
        assert_eq!(record.number.as_deref(), Some("2"));
    }

    #[test]
    fn a_header_after_an_invisible_character_is_a_header() {
        let file = read(
            "!Account\nNA\n^\n!Type:Bank\nD1/5/26\nT1\n^\n\u{feff}!Account\nNB\n^\n!Type:Bank\nD1/6/26\nT2\n^\n",
        );
        let names = file.registers.iter().map(|r| r.account.as_ref());
        let names: Vec<_> = names.map(|a| a.map(|a| a.name.as_str())).collect();
        assert_eq!(names, [Some("A"), Some("B")]);
    }

    #[test]
    fn category_flags_tax_lines_and_tags_are_read() {
        let file = read(
            "!Type:Cat\nNGifts\nDTo charity\nT\nE\nRSchedule A:Cash charity\n^\nNPay\nI\nT\n^\nNFun\n^\n\
             !Type:Tag\nNLake house\nDThe cabin\n^\n",
        );
        assert_eq!(
            file.categories,
            [
                QifCategory {
                    name: "Gifts".to_string(),
                    description: Some("To charity".to_string()),
                    income: false,
                    expense: true,
                    tax_related: true,
                    tax_schedule: Some("Schedule A:Cash charity".to_string()),
                },
                QifCategory {
                    name: "Pay".to_string(),
                    income: true,
                    tax_related: true,
                    ..QifCategory::default()
                },
                QifCategory {
                    name: "Fun".to_string(),
                    ..QifCategory::default()
                },
            ]
        );
        assert_eq!(
            file.tags,
            [QifTag {
                name: "Lake house".to_string(),
                description: Some("The cabin".to_string()),
            }]
        );
        assert_eq!((file.ignored, file.skipped_sections), (vec![], vec![]));
    }

    #[test]
    fn a_register_is_named_even_by_an_opening_record_that_cannot_be_read() {
        let file = read("!Type:Bank\nDnever\nT5\nPOpening Balance\nL[Joint]\n^\nD1/5/26\nT1\n^\n");
        assert_eq!(file.registers[0].opens.as_deref(), Some("Joint"));
        assert_eq!(file.problems[0].account.as_deref(), Some("Joint"));
    }

    proptest::proptest! {
        /// Hostile bytes never panic: they parse or are refused.
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = parse(&bytes);
            let _ = sniff(&bytes);
        }

        /// Arbitrary lines under a register header never panic either — this
        /// reaches the field and number readers, which raw bytes rarely do.
        #[test]
        fn arbitrary_register_lines_never_panic(
            lines in proptest::collection::vec("[DTUPMNCLSE$YIQO^!%A][ -~]{0,24}", 0..64)
        ) {
            let text = format!("!Type:Invst\n{}\n!Type:Bank\n{}\n", lines.join("\n"), lines.join("\n"));
            let _ = parse(text.as_bytes());
        }

        /// No line goes quietly: each one's text is in the record, in a
        /// problem, or counted, whatever order the lines come in.
        #[test]
        fn every_line_is_accounted_for(
            lines in proptest::collection::vec("[DTUPMmNCLSEAXK$%Fz][a-zA-Z0-9 .]{1,6}", 1..14)
        ) {
            let file = parse(format!("!Type:Bank\nD1/5/26\nT1\n{}\n^\n", lines.join("\n")).as_bytes())
                .expect("parses");
            let ignored: Vec<usize> = file.ignored.iter().flat_map(|i| i.lines.clone()).collect();
            let kept: String = file.registers[0]
                .records
                .iter()
                .map(|record| format!("{record:?}"))
                .chain(file.problems.iter().map(|problem| problem.text.clone()))
                .collect();
            for (at, line) in lines.iter().enumerate() {
                let (code, value) = line.split_at(1);
                let value = value.trim();
                // Numbers and marks are kept as what they mean.
                let as_value = amount(value, None).is_ok() || (code == "C" && status_mark(value).is_some());
                proptest::prop_assert!(
                    value.is_empty() || as_value || ignored.contains(&(at + 4)) || kept.contains(value),
                    "{line:?} is nowhere in {file:?}"
                );
            }
        }

        /// Arbitrary date-ish strings never panic.
        #[test]
        fn arbitrary_dates_never_panic(raw in proptest::collection::vec("[0-9/'. -]{0,14}", 1..8)) {
            let dates: Vec<(&str, usize)> = raw.iter().map(|value| (value.as_str(), 1)).collect();
            let _ = resolve_dates(&dates);
        }
    }
}
