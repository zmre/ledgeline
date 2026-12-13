//! Keeping QuickBooks' own account names, and reading QuickBooks' **Account
//! List** report for their types and tags.
//!
//! The QuickBooks Journal report ([`crate::qb_journal`]) names every account
//! but says nothing about what kind of account it is. An import can therefore
//! either map each QuickBooks account to an account of the user's own through
//! a plain alias ([`crate::qb_import`], "rename"), or keep QuickBooks' names
//! and declare each one with a `type:` and Ledgeline's report tags ("keep").
//! Kept names without declarations would fall out of every statement:
//! `1520 Computer & Office Equipment` infers no type.
//!
//! # The Account List report
//!
//! Reports → Account List, exported to Excel or CSV: a title band (company
//! name, `Account List`), a header row, one row per account, a `TOTAL` row and
//! a generation-timestamp footer. The header names the columns:
//!
//! ```text
//! Account # | Account Name | Type | Detail type | Description | Total balance
//! ```
//!
//! The header is found by its labels ([`parse_account_list`]), never by a
//! row number, and only the name and type columns are required. Every row
//! without a type (the `TOTAL` row, the footer, a blank line) is skipped.
//! `Total balance` is never read: it is the report's own figure as of the day
//! it ran, and the journal computes balances from its transactions.
//!
//! ## Two spellings of one account name
//!
//! The list writes a sub-account as `Parent:Child`, with each account's number
//! in its own column. The Journal report writes the same account with EACH
//! segment prefixed by THAT segment's own number:
//! `1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr`.
//! [`ListAccount::export_name`] rebuilds the second spelling from the first,
//! looking up each prefix's own row for its number; an unnumbered account's
//! segment carries no prefix. That spelling is what the two reports are
//! matched on.
//!
//! # QuickBooks types become hledger types and Ledgeline tags
//!
//! [`classify`] is the one table. It uses only the tag names and values
//! Ledgeline already reads (`bsgroup:`, `bsterm:`, `issection:`, `kpi:`,
//! `valuation:`), and never writes a tag that only repeats a default: an
//! Income account needs no `issection: revenue` and an Expenses account no
//! `issection: opex`, because that is where untagged revenue and expense
//! accounts land; a Bank account needs no `bsgroup:` because `type: C` puts it
//! on the cash line. Matching QuickBooks' Type and Detail type labels is
//! matching QuickBooks' own closed vocabulary, never the user's account names.
//!
//! # Without a list
//!
//! [`suggest_type_from_number`] reads the account number's leading digit
//! against the usual QuickBooks numbering (1 assets, 2 liabilities, 3 equity,
//! 4 income, 5–9 expenses), and failing that the net sign of the account's
//! postings suggests revenue or expense. Both are suggestions a person
//! confirms; neither ever declares anything on its own.
//!
//! # Names hledger can't hold
//!
//! [`sanitize_name`] rewrites only what hledger, or Ledgeline's declaration
//! writer, would read differently from what QuickBooks meant. It is a pure
//! function of the QuickBooks name, so a re-import produces the same names and
//! its `id:` matching keeps working.

use crate::accounts::tags::has_tag;
use crate::decimal::Dec;
use crate::model::{AliasDirective, Journal};
use crate::qb_import::resolve_account;
use crate::qb_journal::{ImportSource, QbJournal};
use crate::reports::{AccountType, parse_account_type_tag};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use thiserror::Error;

// ===========================================================================
// The import's two modes
// ===========================================================================

/// What a QuickBooks import does with QuickBooks' account names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NameMode {
    /// Map each QuickBooks account to an account of your own through a plain
    /// alias.
    Rename,
    /// Keep QuickBooks' names, declaring each with its type and tags.
    Keep,
}

impl NameMode {
    /// The wire spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Keep => "keep",
        }
    }

    /// The wire spelling read back; `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "rename" => Some(Self::Rename),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

/// The mode an import starts in, read off the journal itself so that the
/// choice made for a ledger the first time is the one offered every time
/// after, with nothing stored anywhere else.
///
/// - The export's names already in the journal (declared or posted to, and not
///   rewritten by an alias) outnumbering the accounts an alias maps: keep.
/// - The other way round: rename.
/// - Neither (a first import): keep for a journal with no transactions yet —
///   a brand-new ledger, which has no chart of its own to map onto — and
///   rename for one that has books of its own.
///
/// Only QuickBooks offers keep; every other source is always rename.
#[must_use]
pub fn default_mode(parsed: &QbJournal, journal: &Journal) -> NameMode {
    if parsed.source != ImportSource::QuickBooks {
        return NameMode::Rename;
    }
    let aliases: Vec<&AliasDirective> = crate::qb_import::plain_aliases(journal);
    let known = known_accounts(journal);
    let (mut kept, mut mapped) = (0usize, 0usize);
    for raw in export_accounts(parsed) {
        if resolve_account(&raw, &aliases).is_some() {
            mapped += 1;
        } else if known.contains(sanitize_name(&raw).as_str()) {
            kept += 1;
        }
    }
    match kept.cmp(&mapped) {
        std::cmp::Ordering::Greater => NameMode::Keep,
        std::cmp::Ordering::Less => NameMode::Rename,
        std::cmp::Ordering::Equal if journal.transactions.is_empty() => NameMode::Keep,
        std::cmp::Ordering::Equal => NameMode::Rename,
    }
}

/// Every account the journal declares or posts to.
fn known_accounts(journal: &Journal) -> BTreeSet<&str> {
    journal
        .accounts
        .iter()
        .map(|decl| decl.name.0.as_str())
        .chain(
            journal
                .transactions
                .iter()
                .flat_map(|txn| &txn.postings)
                .map(|posting| posting.account.0.as_str()),
        )
        .collect()
}

/// Every distinct account the export posts to, in first-seen order.
#[must_use]
pub fn export_accounts(parsed: &QbJournal) -> Vec<String> {
    let mut seen = BTreeSet::new();
    parsed
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| seen.insert(posting.account.as_str()))
        .map(|posting| posting.account.clone())
        .collect()
}

/// The account a QuickBooks name is written as in keep mode: an alias the
/// journal already has for it wins (so switching modes never undoes a mapping
/// someone made), else the name itself, sanitized.
#[must_use]
pub fn keep_account(raw: &str, aliases: &[&AliasDirective]) -> String {
    resolve_account(raw, aliases).unwrap_or_else(|| sanitize_name(raw))
}

// ===========================================================================
// Sanitizing
// ===========================================================================

/// Longest account name written, in bytes: the accounts editor's own limit.
const MAX_NAME_BYTES: usize = crate::accounts::MAX_NAME_BYTES;

/// `raw` as an account name hledger reads back as written and Ledgeline's
/// declaration writer accepts.
///
/// Each `:`-separated segment is rewritten on its own:
///
/// - a control character (a tab or a line break included) becomes a space;
/// - `;` becomes `,`: it starts a comment wherever it appears, and has no
///   escape;
/// - `#` becomes `No.`: Ledgeline's `account` directive writer refuses it,
///   since a `#` after whitespace is a comment in a directive's block;
/// - runs of spaces collapse to one (two spaces end an account name), and the
///   segment is trimmed.
///
/// Empty segments are dropped (`A::B`, a leading or trailing `:`), and a name
/// that would begin with `(` or `[` loses that bracket and its partner: hledger
/// reads a posting account so written as a virtual posting, and refuses it in
/// an `account` directive. A name longer than the editor's limit is cut at a
/// character boundary. A name with nothing left is `Unnamed`.
///
/// Pure: the same QuickBooks name always gives the same account, which is what
/// keeps a re-import's `id:` matching working.
#[must_use]
pub fn sanitize_name(raw: &str) -> String {
    let segments: Vec<String> = raw
        .split(':')
        .map(|segment| {
            let cleaned: String = segment
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect::<String>()
                .replace(';', ",")
                .replace('#', "No.");
            cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    let mut name = segments.join(":");
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(rest) = name.strip_prefix(open) {
            let rest = match rest.find(close) {
                Some(at) => format!("{}{}", &rest[..at], &rest[at + close.len_utf8()..]),
                None => rest.to_string(),
            };
            name = rest
                .split(':')
                .map(|segment| segment.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|segment| !segment.is_empty())
                .collect::<Vec<_>>()
                .join(":");
        }
    }
    if name.len() > MAX_NAME_BYTES {
        let mut cut = MAX_NAME_BYTES;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
        name = name.trim_end_matches([' ', ':']).to_string();
    }
    if name.is_empty() {
        "Unnamed".to_string()
    } else {
        name
    }
}

/// Longest note written, in bytes: the accounts editor's own limit.
const MAX_NOTE_BYTES: usize = crate::accounts::MAX_NOTE_BYTES;

/// A QuickBooks account Description as an `account` declaration's note — the
/// free text Settings → Accounts shows and edits as the Note.
///
/// Line breaks and other control characters become spaces and `;` becomes
/// `,`. A colon that would make a comma-separated part of the note read back
/// as a tag (`Note: see binder`) becomes ` -`, since hledger would otherwise
/// read `Note` as a tag name. Cut at the editor's length limit, with `…`.
#[must_use]
pub fn declaration_note(description: &str) -> String {
    let flat: String = description
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .replace(';', ",");
    let mut note = flat
        .split(',')
        .map(|segment| {
            if crate::parse::tag_in_segment(segment).is_some() {
                segment.replace(':', " -")
            } else {
                segment.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if note.len() > MAX_NOTE_BYTES {
        let mut cut = MAX_NOTE_BYTES - '…'.len_utf8();
        while !note.is_char_boundary(cut) {
            cut -= 1;
        }
        note.truncate(cut);
        note = note.trim_end().to_string();
        note.push('…');
    }
    note.trim_matches([' ', ',']).to_string()
}

// ===========================================================================
// The Account List report
// ===========================================================================

/// One row of QuickBooks' Account List.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAccount {
    /// The account's own number (`Account #`), when it has one.
    pub number: Option<String>,
    /// The name as the list writes it: `Parent:Child`, no numbers.
    pub list_name: String,
    /// The name as the Journal report writes it: each segment prefixed with
    /// that segment's own number, `1520 Parent:1521 Child`.
    pub export_name: String,
    /// QuickBooks' Type: `Bank`, `Other Current Assets`, `Expenses` …
    pub qb_type: String,
    /// QuickBooks' Detail type, when the list has the column and the row a
    /// value.
    pub detail_type: Option<String>,
    /// The account's Description, when it has one.
    pub description: Option<String>,
}

/// A parsed Account List: every account row, in the report's order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountList {
    pub accounts: Vec<ListAccount>,
}

/// Why an Account List was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum AccountListError {
    #[error(
        "no Account List header was found: the file needs a row naming at least an Account Name \
         (or Account) column and a Type column"
    )]
    NoHeader,
    #[error("the Account List names no accounts")]
    NoAccounts,
}

/// The columns of an Account List, by index.
#[derive(Debug, Clone, Copy)]
struct ListColumns {
    number: Option<usize>,
    name: usize,
    kind: usize,
    detail: Option<usize>,
    description: Option<usize>,
}

/// A header label, normalized for matching: lowercase, single-spaced, without
/// a trailing `.` or `:`.
fn label(cell: &str) -> String {
    cell.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_end_matches(['.', ':'])
        .to_string()
}

fn columns_of(row: &[String]) -> Option<ListColumns> {
    let labels: Vec<String> = row.iter().map(|cell| label(cell)).collect();
    let find = |names: &[&str]| {
        labels
            .iter()
            .position(|label| names.contains(&label.as_str()))
    };
    let name = find(&[
        "account name",
        "account",
        "name",
        "full name",
        "account full name",
    ])?;
    let kind = find(&["type", "account type"])?;
    Some(ListColumns {
        number: find(&[
            "account #",
            "account number",
            "account no",
            "acct #",
            "acct no",
            "number",
            "#",
        ]),
        name,
        kind,
        detail: find(&["detail type", "account detail type", "detail", "subtype"]),
        description: find(&["description", "account description", "memo"]),
    })
}

/// Read an Account List from its rows of cell text — a workbook's first sheet
/// or a CSV, already read by [`crate::convert`].
///
/// The header is the first row naming an account-name column and a type
/// column; the number, detail type and description columns are optional.
/// Every row below it with a name and a type is an account; anything else
/// (the `TOTAL` row, the timestamp footer, a blank row) is skipped.
///
/// # Errors
/// [`AccountListError::NoHeader`] without a header row, and
/// [`AccountListError::NoAccounts`] when no row below it is an account.
pub fn parse_account_list(rows: &[Vec<String>]) -> Result<AccountList, AccountListError> {
    let (header_at, columns) = rows
        .iter()
        .enumerate()
        .find_map(|(at, row)| columns_of(row).map(|columns| (at, columns)))
        .ok_or(AccountListError::NoHeader)?;
    let cell = |row: &[String], column: Option<usize>| -> Option<String> {
        column
            .and_then(|at| row.get(at))
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    };
    let mut raw: Vec<(
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
    )> = Vec::new();
    for row in &rows[header_at + 1..] {
        let (Some(name), Some(kind)) =
            (cell(row, Some(columns.name)), cell(row, Some(columns.kind)))
        else {
            continue;
        };
        if name.eq_ignore_ascii_case("total") {
            continue;
        }
        let list_name = name.split(':').map(str::trim).collect::<Vec<_>>().join(":");
        raw.push((
            cell(row, columns.number).map(|number| number_text(&number)),
            list_name,
            kind,
            cell(row, columns.detail),
            cell(row, columns.description),
        ));
    }
    if raw.is_empty() {
        return Err(AccountListError::NoAccounts);
    }
    let numbers: HashMap<&str, &str> = raw
        .iter()
        .filter_map(|(number, name, ..)| number.as_deref().map(|number| (name.as_str(), number)))
        .collect();
    let accounts = raw
        .iter()
        .map(
            |(number, list_name, kind, detail, description)| ListAccount {
                number: number.clone(),
                export_name: export_name(list_name, &numbers),
                list_name: list_name.clone(),
                qb_type: kind.clone(),
                detail_type: detail.clone(),
                description: description.clone(),
            },
        )
        .collect();
    Ok(AccountList { accounts })
}

/// [`parse_account_list`] over a table [`crate::convert`] read: its header
/// row (if it took one) and its rows, in order. The header is found again
/// here by its labels, so it makes no difference which row the reader took.
///
/// # Errors
/// As [`parse_account_list`].
pub fn account_list_from_table(
    table: &crate::convert::Tabular,
) -> Result<AccountList, AccountListError> {
    let rows: Vec<Vec<String>> = table.header.iter().chain(&table.rows).cloned().collect();
    parse_account_list(&rows)
}

/// Read an Account List file in this process: an `.xlsx` (or any workbook
/// [`crate::convert`] reads) or a CSV. The server reads workbooks in its
/// sandboxed worker instead and calls [`account_list_from_table`].
///
/// # Errors
/// The reader's refusal, as text, or [`parse_account_list`]'s.
pub fn read_account_list(name: &str, bytes: &[u8]) -> Result<AccountList, String> {
    let format = crate::convert::detect(name, bytes).map_err(|error| error.to_string())?;
    let table = crate::convert::convert(format, bytes).map_err(|error| error.to_string())?;
    account_list_from_table(&table).map_err(|error| error.to_string())
}

/// An account number as text: a whole number a spreadsheet stored as a float
/// (`1520.0`) loses its `.0`.
fn number_text(cell: &str) -> String {
    cell.strip_suffix(".0")
        .map_or_else(|| cell.to_string(), str::to_string)
}

/// `list_name` as the Journal report spells it: every segment prefixed with the
/// number of the account that segment ends, when that account has one.
fn export_name(list_name: &str, numbers: &HashMap<&str, &str>) -> String {
    let segments: Vec<&str> = list_name.split(':').collect();
    (0..segments.len())
        .map(|at| {
            let prefix = segments[..=at].join(":");
            let segment = segments[at];
            match numbers.get(prefix.as_str()) {
                Some(number) if !segment.starts_with(&format!("{number} ")) => {
                    format!("{number} {segment}")
                }
                _ => segment.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(":")
}

impl AccountList {
    /// The list's row for an account the Journal report names `export_name`:
    /// an exact match on the rebuilt name, else one that sanitizes the same
    /// (a stray double space in one report and not the other).
    #[must_use]
    pub fn find(&self, export_name: &str) -> Option<&ListAccount> {
        self.accounts
            .iter()
            .find(|account| account.export_name == export_name)
            .or_else(|| {
                let wanted = sanitize_name(export_name);
                self.accounts
                    .iter()
                    .find(|account| sanitize_name(&account.export_name) == wanted)
            })
    }
}

// ===========================================================================
// QuickBooks Type and Detail type → hledger type and Ledgeline tags
// ===========================================================================

/// What a QuickBooks account becomes: an hledger account type and the
/// Ledgeline tags that place it in the reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QbClass {
    pub account_type: AccountType,
    /// `(tag, value)` pairs, in the order they are written. Never `type:`.
    pub tags: Vec<(&'static str, &'static str)>,
}

/// The balance-sheet line QuickBooks' own balance sheet would print an
/// account of this type under, where Ledgeline has no rule of its own for it.
const AR_LINE: &str = "Accounts receivable";
const AP_LINE: &str = "Accounts payable";

/// QuickBooks' label normalized for matching: lowercase, single-spaced,
/// `&` and `and` treated alike.
fn qb_label(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace(" and ", " & ")
}

/// The hledger type and Ledgeline tags for a QuickBooks Type and Detail type,
/// or `None` for a Type this table does not know (a person then picks one).
///
/// | QuickBooks Type | hledger type | Tags |
/// | --- | --- | --- |
/// | Bank | C | — (type C is the cash line) |
/// | Accounts receivable (A/R) | A | `bsgroup: Accounts receivable`, `kpi: receivable` |
/// | Other Current Assets | A | `bsgroup: Other current assets` |
/// | — Undeposited Funds | C | — |
/// | — Inventory | A | `bsgroup: Inventory` |
/// | — Prepaid Expenses | A | `bsgroup: Other current assets`, `kpi: prepaid` |
/// | Fixed Assets | A | `bsterm: noncurrent`, `bsgroup: Fixed assets` |
/// | — Accumulated Depreciation (or Depletion, Amortization) | A | as above, plus `valuation: depreciation` |
/// | Other Assets | A | `bsterm: noncurrent`, `bsgroup: Other assets` |
/// | — Accumulated Amortization (or Depreciation) | A | as above, plus `valuation: depreciation` |
/// | Accounts payable (A/P) | L | `bsgroup: Accounts payable`, `kpi: payable` |
/// | Credit Card | L | `bsgroup: Credit cards` |
/// | Other Current Liabilities | L | `bsgroup: Other current liabilities` |
/// | — Deferred or Unearned Revenue | L | as above, plus `kpi: deferred-revenue` |
/// | Long Term Liabilities | L | `bsterm: noncurrent`, `bsgroup: Long-term debt` |
/// | Equity | E | — |
/// | Income | R | — (untagged revenue is the Revenue box) |
/// | Other Income | R | `issection: other` |
/// | Cost of Goods Sold | X | `issection: cogs` |
/// | Expenses | X | — (untagged expenses are the Expenses box) |
/// | — Advertising/Promotional | X | `kpi: sales-marketing` |
/// | — Legal & Professional Fees, Office/General Administrative Expenses | X | `kpi: ga` |
/// | — Interest Paid | X | `issection: interest` |
/// | — Income Tax Expense | X | `issection: tax` |
/// | Other Expense | X | `issection: other` |
/// | — Depreciation, Amortization | X | `issection: depreciation` |
/// | — Income Tax Expense | X | `issection: tax` |
#[must_use]
pub fn classify(qb_type: &str, detail_type: Option<&str>) -> Option<QbClass> {
    let kind = qb_label(qb_type);
    let detail = detail_type.map(qb_label).unwrap_or_default();
    let class = |account_type, tags: &[(&'static str, &'static str)]| QbClass {
        account_type,
        tags: tags.to_vec(),
    };
    let accumulated = detail.starts_with("accumulated ");
    let depreciation = ("valuation", "depreciation");
    let noncurrent = ("bsterm", "noncurrent");
    Some(match kind.as_str() {
        "bank" => class(AccountType::Cash, &[]),
        "accounts receivable" | "accounts receivable (a/r)" | "a/r" => class(
            AccountType::Asset,
            &[("bsgroup", AR_LINE), ("kpi", "receivable")],
        ),
        "other current assets" | "other current asset" => match detail.as_str() {
            "undeposited funds" => class(AccountType::Cash, &[]),
            "inventory" => class(AccountType::Asset, &[("bsgroup", "Inventory")]),
            "prepaid expenses" => class(
                AccountType::Asset,
                &[("bsgroup", "Other current assets"), ("kpi", "prepaid")],
            ),
            _ => class(AccountType::Asset, &[("bsgroup", "Other current assets")]),
        },
        "fixed assets" | "fixed asset" | "property, plant & equipment" => {
            let mut tags = vec![noncurrent, ("bsgroup", "Fixed assets")];
            if accumulated {
                tags.push(depreciation);
            }
            class(AccountType::Asset, &tags)
        }
        "other assets" | "other asset" | "other non-current assets" => {
            let mut tags = vec![noncurrent, ("bsgroup", "Other assets")];
            if accumulated {
                tags.push(depreciation);
            }
            class(AccountType::Asset, &tags)
        }
        "accounts payable" | "accounts payable (a/p)" | "a/p" => class(
            AccountType::Liability,
            &[("bsgroup", AP_LINE), ("kpi", "payable")],
        ),
        "credit card" => class(AccountType::Liability, &[("bsgroup", "Credit cards")]),
        "other current liabilities" | "other current liability" => {
            let mut tags = vec![("bsgroup", "Other current liabilities")];
            if detail.contains("deferred revenue") || detail.contains("unearned revenue") {
                tags.push(("kpi", "deferred-revenue"));
            }
            class(AccountType::Liability, &tags)
        }
        "long term liabilities"
        | "long-term liabilities"
        | "long term liability"
        | "long-term liability"
        | "non-current liabilities" => class(
            AccountType::Liability,
            &[noncurrent, ("bsgroup", "Long-term debt")],
        ),
        "equity" => class(AccountType::Equity, &[]),
        "income" => class(AccountType::Revenue, &[]),
        "other income" => class(AccountType::Revenue, &[("issection", "other")]),
        "cost of goods sold" | "cost of sales" => {
            class(AccountType::Expense, &[("issection", "cogs")])
        }
        "expenses" | "expense" => match detail.as_str() {
            "advertising/promotional" => class(AccountType::Expense, &[("kpi", "sales-marketing")]),
            "legal & professional fees" | "office/general administrative expenses" => {
                class(AccountType::Expense, &[("kpi", "ga")])
            }
            "interest paid" => class(AccountType::Expense, &[("issection", "interest")]),
            "income tax expense" => class(AccountType::Expense, &[("issection", "tax")]),
            _ => class(AccountType::Expense, &[]),
        },
        "other expense" | "other expenses" => match detail.as_str() {
            "depreciation" | "amortization" | "amortisation" => {
                class(AccountType::Expense, &[("issection", "depreciation")])
            }
            "income tax expense" => class(AccountType::Expense, &[("issection", "tax")]),
            _ => class(AccountType::Expense, &[("issection", "other")]),
        },
        _ => return None,
    })
}

/// The single-letter `type:` code Ledgeline writes.
#[must_use]
pub fn type_letter(account_type: AccountType) -> &'static str {
    match account_type {
        AccountType::Asset => "A",
        AccountType::Liability => "L",
        AccountType::Equity => "E",
        AccountType::Revenue => "R",
        AccountType::Expense => "X",
        AccountType::Cash => "C",
        AccountType::Conversion => "V",
        AccountType::Gain => "G",
    }
}

/// A `type:` code from a request: one of the eight single letters, exactly.
#[must_use]
pub fn parse_type_letter(code: &str) -> Option<AccountType> {
    match code {
        "A" => Some(AccountType::Asset),
        "L" => Some(AccountType::Liability),
        "E" => Some(AccountType::Equity),
        "R" => Some(AccountType::Revenue),
        "X" => Some(AccountType::Expense),
        "C" => Some(AccountType::Cash),
        "V" => Some(AccountType::Conversion),
        "G" => Some(AccountType::Gain),
        _ => None,
    }
}

// ===========================================================================
// Fallbacks without a list
// ===========================================================================

/// The number an export account name carries on its last segment
/// (`1520 Parent:1521 Child` → `1521`), when that segment starts with one.
#[must_use]
pub fn account_number(export_name: &str) -> Option<&str> {
    let leaf = export_name.rsplit(':').next()?.trim_start();
    let number = leaf.split_whitespace().next()?;
    (number.len() >= 3 && number.chars().all(|ch| ch.is_ascii_digit()) && leaf.len() > number.len())
        .then_some(number)
}

/// A type suggested by the account number's leading digit, read against the
/// usual QuickBooks numbering: 1 assets, 2 liabilities, 3 equity, 4 income,
/// 5 to 9 cost of sales and expenses. Only a suggestion: numbering is the
/// company's own choice.
#[must_use]
pub fn suggest_type_from_number(export_name: &str) -> Option<AccountType> {
    match account_number(export_name)?.chars().next()? {
        '1' => Some(AccountType::Asset),
        '2' => Some(AccountType::Liability),
        '3' => Some(AccountType::Equity),
        '4' => Some(AccountType::Revenue),
        '5'..='9' => Some(AccountType::Expense),
        _ => None,
    }
}

/// The type the net sign of each account's postings suggests: a credit
/// balance reads as revenue, a debit balance as expense. The same rule
/// [`crate::qb_import::classify_remaining_by_sign`] applies to a QIF
/// category, and as weak a signal.
fn types_by_sign(parsed: &QbJournal) -> BTreeMap<&str, AccountType> {
    let mut net: BTreeMap<&str, Dec> = BTreeMap::new();
    for posting in parsed.transactions.iter().flat_map(|txn| &txn.postings) {
        let total = net.entry(&posting.account).or_insert_with(Dec::zero);
        *total = total.add(posting.amount).unwrap_or(*total);
    }
    net.into_iter()
        .map(|(account, total)| {
            let kind = if total < Dec::zero() {
                AccountType::Revenue
            } else {
                AccountType::Expense
            };
            (account, kind)
        })
        .collect()
}

// ===========================================================================
// Keep mode: what to declare
// ===========================================================================

/// Where a suggested type came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TypeSource {
    /// The Account List's Type and Detail type.
    List,
    /// The account number's leading digit.
    Number,
    /// The net sign of its postings.
    Sign,
    /// Its sub-accounts all suggest it (a parent nothing posts to).
    Children,
}

/// One QuickBooks account keep mode would declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepAccount {
    /// The name the export uses.
    pub source: String,
    /// The account it is written as: [`sanitize_name`] of `source`.
    pub name: String,
    /// Nothing in the export posts to it; it is the parent of one that does.
    pub parent_only: bool,
    /// The suggested type, and where it came from.
    pub suggested: Option<(AccountType, TypeSource)>,
    /// The list's Type and Detail type, when the list has the account.
    pub qb_type: Option<String>,
    pub detail_type: Option<String>,
    /// The tags the list's type brings (never `type:`), written only when the
    /// type declared is the list's.
    pub tags: Vec<(String, String)>,
    /// The list's Description, as a note.
    pub note: String,
}

/// A QuickBooks account the journal already declares, and what the Account
/// List would add to its declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredAccount {
    pub source: String,
    pub name: String,
    /// Tags the declaration lacks that the list brings, `type:` included when
    /// it has none. Only ever added, never changed.
    pub add_tags: Vec<(String, String)>,
    /// When the declaration's own type disagrees with the list's: the two,
    /// for a person to read (`declared L, the list says A`). Nothing is
    /// added then.
    pub differs: Option<String>,
}

/// Everything keep mode needs to show before it writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeepPlan {
    /// Accounts to declare, parents before their sub-accounts.
    pub pending: Vec<KeepAccount>,
    /// Accounts already declared, with what the list would add.
    pub declared: Vec<DeclaredAccount>,
    /// How many export accounts an alias already maps (they keep that
    /// mapping).
    pub aliased: usize,
    /// Every export account whose name had to change: `(QuickBooks name,
    /// written name)`.
    pub sanitized: Vec<(String, String)>,
}

/// What the Account List says about the export: the list accounts nothing in
/// the export uses, and the export accounts the list doesn't have.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListMatch {
    /// List accounts (Journal-report spelling) the export never posts to
    /// and that are no parent of one it does.
    pub unused: Vec<String>,
    /// Export accounts the list doesn't name.
    pub missing: Vec<String>,
}

/// How the Account List lines up with the export.
#[must_use]
pub fn list_match(parsed: &QbJournal, list: &AccountList) -> ListMatch {
    let used = export_accounts(parsed);
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    let mut missing = Vec::new();
    for raw in &used {
        for name in with_ancestors(raw) {
            match list.find(&name) {
                Some(account) => {
                    wanted.insert(account.export_name.clone());
                }
                None if name == *raw => missing.push(raw.clone()),
                None => {}
            }
        }
    }
    let unused = list
        .accounts
        .iter()
        .filter(|account| !wanted.contains(&account.export_name))
        .map(|account| account.export_name.clone())
        .collect();
    ListMatch { unused, missing }
}

/// `raw`'s QuickBooks parents, outermost first, then `raw` itself:
/// `a:b:c` → `a`, `a:b`, `a:b:c`.
fn with_ancestors(raw: &str) -> Vec<String> {
    let segments: Vec<&str> = raw.split(':').collect();
    (1..=segments.len())
        .map(|end| segments[..end].join(":"))
        .collect()
}

/// The tags a class brings, as owned pairs.
fn owned_tags(class: &QbClass) -> Vec<(String, String)> {
    class
        .tags
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// What keep mode would declare for `parsed` in `journal`, with `list` when one
/// was given.
///
/// Every account the export posts to, and every QuickBooks parent of one, is
/// either already mapped by an alias (left alone), already declared (left as
/// written, but the list's missing tags are offered), or pending a
/// declaration. A pending account's suggested type is the list's, else its
/// number's, else its postings' sign; a parent nothing posts to and the list
/// doesn't type takes the type its sub-accounts all suggest.
#[must_use]
pub fn keep_plan(parsed: &QbJournal, journal: &Journal, list: Option<&AccountList>) -> KeepPlan {
    let aliases = crate::qb_import::plain_aliases(journal);
    let used = export_accounts(parsed);
    let declared_names: BTreeMap<&str, &crate::model::AccountDeclaration> = journal
        .accounts
        .iter()
        .map(|decl| (decl.name.0.as_str(), decl))
        .collect();
    let signs = types_by_sign(parsed);

    // Every account to consider, parents first, each once.
    let mut order: Vec<(String, bool)> = Vec::new();
    let mut seen = BTreeSet::new();
    let posted: BTreeSet<&str> = used.iter().map(String::as_str).collect();
    let mut aliased = 0;
    for raw in &used {
        if resolve_account(raw, &aliases).is_some() {
            aliased += 1;
            continue;
        }
        for name in with_ancestors(raw) {
            if seen.insert(name.clone()) {
                let parent_only = !posted.contains(name.as_str());
                order.push((name, parent_only));
            }
        }
    }

    let mut plan = KeepPlan {
        aliased,
        ..KeepPlan::default()
    };
    for raw in &used {
        let name = sanitize_name(raw);
        if resolve_account(raw, &aliases).is_none() && name != *raw {
            plan.sanitized.push((raw.clone(), name));
        }
    }

    let mut pending: Vec<KeepAccount> = Vec::new();
    for (source, parent_only) in order {
        let name = sanitize_name(&source);
        let listed = list.and_then(|list| list.find(&source));
        let class = listed.and_then(|row| classify(&row.qb_type, row.detail_type.as_deref()));
        if let Some(decl) = declared_names.get(name.as_str()) {
            if let (Some(class), Some(_)) = (&class, listed) {
                plan.declared
                    .push(declared_additions(&source, &name, decl, class, journal));
            }
            continue;
        }
        let suggested = class
            .as_ref()
            .map(|class| (class.account_type, TypeSource::List))
            .or_else(|| suggest_type_from_number(&source).map(|kind| (kind, TypeSource::Number)))
            .or_else(|| {
                signs
                    .get(source.as_str())
                    .map(|kind| (*kind, TypeSource::Sign))
            });
        pending.push(KeepAccount {
            source,
            name,
            parent_only,
            suggested,
            qb_type: listed.map(|row| row.qb_type.clone()),
            detail_type: listed.and_then(|row| row.detail_type.clone()),
            tags: class.as_ref().map(owned_tags).unwrap_or_default(),
            note: listed
                .and_then(|row| row.description.as_deref())
                .map(declaration_note)
                .unwrap_or_default(),
        });
    }
    // A parent with nothing of its own to go on takes its sub-accounts' type
    // when they all agree.
    let suggestions: Vec<(String, Option<AccountType>)> = pending
        .iter()
        .map(|account| {
            (
                account.source.clone(),
                account.suggested.map(|(kind, _)| kind),
            )
        })
        .collect();
    for account in &mut pending {
        if account.suggested.is_some() {
            continue;
        }
        let prefix = format!("{}:", account.source);
        let below: BTreeSet<&str> = suggestions
            .iter()
            .filter(|(source, _)| source.starts_with(&prefix))
            .filter_map(|(_, kind)| kind.map(type_letter))
            .collect();
        if let [only] = below.into_iter().collect::<Vec<_>>()[..] {
            account.suggested = parse_type_letter(only).map(|kind| (kind, TypeSource::Children));
        }
    }
    plan.pending = pending;
    plan
}

/// The first value of `tag` on a declaration, trimmed.
fn tag_value<'a>(tags: &'a [(String, String)], tag: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(key, _)| key == tag)
        .map(|(_, value)| value.trim())
}

/// What the list would add to an existing declaration of `name`.
fn declared_additions(
    source: &str,
    name: &str,
    decl: &crate::model::AccountDeclaration,
    class: &QbClass,
    journal: &Journal,
) -> DeclaredAccount {
    let own_type = tag_value(&decl.tags, "type").and_then(parse_account_type_tag);
    let mut wanted = vec![(
        "type".to_string(),
        type_letter(class.account_type).to_string(),
    )];
    wanted.extend(owned_tags(class));
    let differs = own_type
        .filter(|declared| *declared != class.account_type)
        .map(|declared| {
            format!(
                "declared {}, the Account List says {}",
                type_letter(declared),
                type_letter(class.account_type)
            )
        });
    let add_tags = if differs.is_some() {
        Vec::new()
    } else {
        let inherited = Inheritance::of(journal, &[]);
        wanted
            .into_iter()
            .filter(|(key, _)| !has_tag(&decl.comment, key) && tag_value(&decl.tags, key).is_none())
            .filter(|(key, value)| !inherited.inherits(name, key, value))
            .collect()
    };
    DeclaredAccount {
        source: source.to_string(),
        name: name.to_string(),
        add_tags,
        differs,
    }
}

// ===========================================================================
// Declarations, without the tags a parent already gives
// ===========================================================================

/// One `account` declaration to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDeclaration {
    pub name: String,
    /// `type:` first, then the rest, in the order they are written.
    pub tags: Vec<(String, String)>,
    pub note: String,
}

/// The tag values accounts get from their declared ancestors: the journal's
/// own declarations plus a batch about to be written.
struct Inheritance<'a> {
    tags: BTreeMap<&'a str, &'a [(String, String)]>,
}

impl<'a> Inheritance<'a> {
    fn of(journal: &'a Journal, batch: &'a [NewDeclaration]) -> Self {
        let mut tags: BTreeMap<&str, &[(String, String)]> = journal
            .accounts
            .iter()
            .map(|decl| (decl.name.0.as_str(), decl.tags.as_slice()))
            .collect();
        for decl in batch {
            tags.insert(decl.name.as_str(), decl.tags.as_slice());
        }
        Self { tags }
    }

    /// Whether `account`'s nearest declared ancestor that sets `key` sets it
    /// to `value` (for `type:`, the same type however spelled).
    fn inherits(&self, account: &str, key: &str, value: &str) -> bool {
        let mut at = account;
        while let Some((parent, _)) = at.rsplit_once(':') {
            at = parent;
            if let Some(found) = self.tags.get(at).and_then(|tags| tag_value(tags, key)) {
                return if key == "type" {
                    parse_account_type_tag(found).is_some()
                        && parse_account_type_tag(found) == parse_account_type_tag(value)
                } else {
                    found == value
                };
            }
        }
        false
    }
}

/// `batch` with every tag dropped that the account would inherit unchanged
/// from a declared parent (in the journal or earlier in the batch), the way
/// Ledgeline's own charts tag a parent and leave its sub-accounts bare. Tags
/// inherit down the tree in hledger and in every Ledgeline report that reads
/// them, so the meaning is the same, with less to read.
#[must_use]
pub fn without_inherited(journal: &Journal, batch: Vec<NewDeclaration>) -> Vec<NewDeclaration> {
    let pruned: Vec<Vec<(String, String)>> = {
        let inheritance = Inheritance::of(journal, &batch);
        batch
            .iter()
            .map(|decl| {
                decl.tags
                    .iter()
                    .filter(|(key, value)| !inheritance.inherits(&decl.name, key, value))
                    .cloned()
                    .collect()
            })
            .collect()
    };
    batch
        .into_iter()
        .zip(pruned)
        .map(|(decl, tags)| NewDeclaration { tags, ..decl })
        .collect()
}

/// The declaration keep mode writes for `account` declared as `account_type`:
/// the list's tags only when that is the list's own type (a person who picked
/// another type is not given tags that belong to the first).
#[must_use]
pub fn keep_declaration(account: &KeepAccount, account_type: AccountType) -> NewDeclaration {
    let listed =
        matches!(account.suggested, Some((kind, TypeSource::List)) if kind == account_type);
    let mut tags = vec![("type".to_string(), type_letter(account_type).to_string())];
    if listed {
        tags.extend(account.tags.iter().cloned());
    }
    NewDeclaration {
        name: account.name.clone(),
        tags,
        note: account.note.clone(),
    }
}

/// The declaration rename mode offers a NEW target account: the list's type,
/// tags and description for the QuickBooks account mapped to it.
#[must_use]
pub fn rename_declaration(target: &str, listed: &ListAccount) -> Option<NewDeclaration> {
    let class = classify(&listed.qb_type, listed.detail_type.as_deref())?;
    let mut tags = vec![(
        "type".to_string(),
        type_letter(class.account_type).to_string(),
    )];
    tags.extend(owned_tags(&class));
    Some(NewDeclaration {
        name: target.to_string(),
        tags,
        note: listed
            .description
            .as_deref()
            .map(declaration_note)
            .unwrap_or_default(),
    })
}

#[cfg(test)]
#[path = "qb_accounts_tests.rs"]
mod tests;
