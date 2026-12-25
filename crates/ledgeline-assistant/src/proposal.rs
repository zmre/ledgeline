//! Proposals: the only way the assistant changes anything.
//!
//! A proposal is a list of typed edits, each mapped onto the journal
//! editor's own operations, plus invariants the model promises hold. It is
//! **staged** on a clone of the server's [`JournalEditor`] (in memory; the
//! books are untouched), and checked:
//!
//! 1. every edit applies, the journal re-parses and balances (the editor's
//!    own validation);
//! 2. no transaction outside the proposal changed (a multiset diff of every
//!    transaction's source text);
//! 3. no amount names a commodity the books don't have;
//! 4. `hledger check` (basic, accounts, commodities) on a scratch copy of the
//!    staged include tree: a check that passed before and fails after fails
//!    the proposal. Without hledger (iOS) or a scratch copy, the same three
//!    checks are answered from the parsed journals
//!    ([`ledgeline_core::hledger_check`]);
//! 5. each declared invariant, by running hledger on the old and new trees
//!    and comparing exact amounts.
//!
//! Any failed check means **no approval**: only send back or discard.
//! Approval re-applies the same edits to the real editor under its lock,
//! insists the result is byte-identical to what was staged, and saves through
//! the normal conditional write.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use ledgeline_core::edit::{EditOp, InsertPosition};
use ledgeline_core::hledger_check::Command as HledgerCommand;
use ledgeline_core::model::{Journal, Status, Tindex, Transaction};
use ledgeline_core::vault::VaultPath;
use ledgeline_core::{JournalEditor, parse_journal};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use super::datasets::{self, Cell, Styles};
use super::tools::books::query_terms;
use crate::Host;

pub(crate) mod input;
mod native;
pub(crate) use input::read_input;

/// The most edits one proposal may carry. Larger changes are bulk edits.
pub(crate) const MAX_EDITS: usize = 200;

// ---------------------------------------------------------------------------
// What the model sends
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProposalInput {
    pub(crate) title: String,
    pub(crate) rationale: String,
    pub(crate) edits: Vec<EditInput>,
    #[serde(default)]
    pub(crate) invariants: Vec<InvariantInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PostingInput {
    pub(crate) account: String,
    /// Empty: hledger infers it (at most one per transaction).
    #[serde(default)]
    pub(crate) amount: Option<String>,
    #[serde(default)]
    pub(crate) comment: Option<String>,
}

/// One edit. Existing transactions are named by index AND their current
/// date and description, so an edit aimed at a transaction that has changed
/// (or a mistyped index) is refused rather than misapplied.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum EditInput {
    AddTransaction {
        date: String,
        description: String,
        postings: Vec<PostingInput>,
        #[serde(default)]
        comment: Option<String>,
    },
    EditTransaction {
        index: u32,
        date: String,
        description: String,
        ops: Vec<OpInput>,
    },
    DeleteTransaction {
        index: u32,
        date: String,
        description: String,
    },
    /// `account NAME`, optionally `; type: X`.
    DeclareAccount {
        account: String,
        #[serde(default, rename = "type")]
        account_type: Option<String>,
    },
    /// `commodity FORMAT`, e.g. `1 HOUSE` or `$1,000.00`.
    DeclareCommodity { format: String },
    /// `P DATE COMMODITY PRICE` lines.
    AddPrices {
        commodity: String,
        prices: Vec<PriceInput>,
    },
    /// One operation on every transaction `query` (hledger query syntax)
    /// matches: one query and one operation for the model to get right, and
    /// Rust does the rest.
    Bulk { query: String, op: BulkOp },
    /// Delete an account's `account` directive and the indented comment lines
    /// under it. Refused while any posting or rule still names the account
    /// (or one below it).
    RemoveAccount { account: String },
    /// Rewrite one line outside every transaction: a comment, a blank line or
    /// an `account` directive, named by its file (as `list_files` shows it),
    /// line number and current text. An empty `new` deletes the line.
    EditLine {
        file: String,
        line: usize,
        old: String,
        new: String,
    },
    /// Set (`value`) or remove (no `value`) one tag on an account's
    /// `account` directive, declaring the account when nothing does. Offered
    /// to a host that asks for it (Reporter's account setup);
    /// absent from Ledgeline's schema.
    SetAccountTag {
        account: String,
        name: String,
        #[serde(default)]
        value: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceInput {
    pub(crate) date: String,
    pub(crate) price: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum BulkOp {
    /// Postings to `from` (or below it) move to `to` (keeping any subaccount).
    RenameAccount {
        from: String,
        to: String,
    },
    SetTag {
        name: String,
        value: Option<String>,
    },
    Delete,
    /// Each matched transaction (a revaluation) is removed, and a `P` price
    /// for `commodity` is added on its date: the running balance of
    /// `value_accounts` after it, divided by `units` (default 1). The house
    /// case: unrealized-gain entries become prices.
    MoveAmountIntoPrice {
        commodity: String,
        value_accounts: Vec<String>,
        #[serde(default)]
        units: Option<u32>,
    },
}

/// The most transactions one bulk edit may touch.
const MAX_BULK: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum OpInput {
    SetDescription {
        value: String,
    },
    SetDate {
        value: String,
    },
    SetStatus {
        value: String,
    },
    SetPostingAccount {
        posting: usize,
        account: String,
    },
    SetTag {
        name: String,
        value: Option<String>,
    },
    SetComment {
        value: String,
    },
    /// Replace the written postings at these 0-based positions with `with`:
    /// a split is one posting replaced by several.
    ReplacePostings {
        postings: Vec<usize>,
        with: Vec<PostingInput>,
    },
}

/// What must not change, evaluated by Ledgeline.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum InvariantInput {
    /// The balances of the accounts `query` selects are unchanged — at every
    /// month end when `monthly`, else in total — optionally valued.
    BalanceUnchanged {
        query: Vec<String>,
        #[serde(default)]
        monthly: bool,
        #[serde(default)]
        valuation: Option<String>,
        /// Roll accounts up to this depth first (1 = `assets`, `liabilities`…),
        /// for a refactor that moves money between subaccounts.
        #[serde(default)]
        depth: Option<u32>,
    },
    /// Every posting `query` selects is unchanged (date, description, account, amount).
    RegisterUnchanged { query: Vec<String> },
    /// The number of transactions changes by exactly `delta`.
    TransactionCount { delta: i64 },
    /// Only accounts matching these patterns (`assets:home` covers its
    /// subaccounts; a trailing `*` matches any name starting so) change.
    OnlyAccountsTouched { accounts: Vec<String> },
}

impl InvariantInput {
    fn describe(&self) -> String {
        match self {
            Self::BalanceUnchanged {
                query,
                monthly,
                valuation,
                depth,
            } => format!(
                "balance of {}{} unchanged{}{}",
                query.join(" "),
                depth.map(|d| format!(" (depth {d})")).unwrap_or_default(),
                if *monthly { " at every month end" } else { "" },
                valuation
                    .as_deref()
                    .map(|v| format!(" ({v} value)"))
                    .unwrap_or_default()
            ),
            Self::RegisterUnchanged { query } => {
                format!("postings of {} unchanged", query.join(" "))
            }
            Self::TransactionCount { delta } => format!("transaction count changes by {delta:+}"),
            Self::OnlyAccountsTouched { accounts } => {
                format!("only {} touched", accounts.join(", "))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Building edits
// ---------------------------------------------------------------------------

/// A line of journal text the model gave: no line breaks, no control
/// characters, bounded.
fn one_line(what: &str, text: &str, max: usize) -> Result<String, String> {
    let text = text.trim();
    if text.len() > max || text.chars().any(char::is_control) {
        return Err(format!(
            "{what} must be one line of at most {max} characters"
        ));
    }
    Ok(text.to_string())
}

/// A whole line of a file as the model gave it, indentation kept: one line,
/// no control characters but tabs, bounded.
fn raw_line(what: &str, text: &str) -> Result<String, String> {
    if text.len() > 500 || text.chars().any(|c| c.is_control() && c != '\t') {
        return Err(format!("{what} must be one line of at most 500 characters"));
    }
    Ok(text.to_string())
}

/// A tag name and value `set_account_tag` may write: a name is one word
/// without `:` or `,`; a value is one line without `,` (it would start
/// another tag).
fn account_tag(name: &str, value: Option<&str>) -> Result<(String, Option<String>), String> {
    let name = one_line("a tag name", name, 60)?;
    if name.is_empty() || name.contains([' ', ':', ',', ';']) {
        return Err(format!(
            "\"{name}\" is not a tag name (one word, no ':' or ',')"
        ));
    }
    let value = value
        .map(|value| {
            let value = one_line("a tag value", value, 200)?;
            if value.contains([',', ';']) {
                return Err(format!(
                    "the value \"{value}\" can't hold ',' or ';' (space-separate a list)"
                ));
            }
            Ok(value)
        })
        .transpose()?;
    Ok((name, value))
}

/// `set_account_tag` edits for accounts nothing declares: one `account`
/// directive per account, carrying every tag set on it. Removing a tag from
/// an undeclared account is nothing to do.
fn undeclared_tags(books: &Journal, edits: &[&EditInput]) -> Result<String, Vec<String>> {
    let declared = |name: &str| books.accounts.iter().any(|d| d.name.0 == name);
    let mut by_account: Vec<(String, String)> = Vec::new();
    let mut problems = Vec::new();
    for (n, edit) in edits.iter().enumerate() {
        let EditInput::SetAccountTag {
            account: name,
            name: tag,
            value,
        } = edit
        else {
            continue;
        };
        let checked = account(name).and_then(|name| {
            let (tag, value) = account_tag(tag, value.as_deref())?;
            let declares = edits.iter().any(|other| {
                matches!(other, EditInput::DeclareAccount { account, .. } if account.trim() == name)
            });
            if declares {
                return Err(format!(
                    "declare_account and set_account_tag both name {name}; set_account_tag declares it on its own"
                ));
            }
            Ok((name, tag, value))
        });
        match checked {
            Ok((name, tag, Some(value))) if !declared(&name) => {
                match by_account.iter_mut().find(|(a, _)| *a == name) {
                    Some((_, comment)) => {
                        *comment = ledgeline_core::edit::upsert_tag(comment, &tag, Some(&value))
                    }
                    None => by_account.push((
                        name,
                        ledgeline_core::edit::upsert_tag("", &tag, Some(&value)),
                    )),
                }
            }
            Ok(_) => {}
            Err(error) => problems.push(format!("edit {} of {}: {error}", n + 1, edits.len())),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(by_account
        .into_iter()
        .map(|(name, comment)| format!("account {name}  ;{comment}\n"))
        .collect())
}

fn account(text: &str) -> Result<String, String> {
    let name = one_line("an account name", text, 300)?;
    if name.is_empty() || name.contains("  ") || name.contains('\t') || name.contains(';') {
        return Err(format!(
            "\"{name}\" is not an account name (no double spaces or ';')"
        ));
    }
    // `(acct)` and `[acct]` on a posting line make it a virtual posting,
    // which hledger leaves out of the balance check: never the model's call.
    if name.starts_with(['(', '[']) {
        return Err(format!(
            "\"{name}\" is not an account name Ledgeline will propose (a leading '(' or '[' \
             makes a virtual posting)"
        ));
    }
    Ok(name)
}

/// A comment the model wrote: one line, and no `date:`/`date2:` tag or
/// `[2026-01-02]` bracketed date, which would move the transaction or a
/// posting to another date than the one the proposal shows.
fn model_comment(text: &str) -> Result<String, String> {
    let comment = one_line("a comment", text, 500)?;
    let date_tag = comment
        .split(|c: char| c.is_whitespace() || c == ',')
        .any(|word| word.starts_with("date:") || word.starts_with("date2:"));
    let bracketed = comment.match_indices('[').any(|(at, _)| {
        comment[at + 1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '=')
    });
    if date_tag || bracketed {
        return Err(format!(
            "\"{comment}\" sets a date in a comment (a date: or date2: tag, or [DATE]); give \
             the transaction's date instead"
        ));
    }
    Ok(comment)
}

/// The numeric literals in `text`: digits, joined by single separators
/// (`.`, `,`, `'`, `_`, a space) that are followed by a digit. `$1,234.50`
/// has one, `10 AAPL @ $5` two, `{$10, 2026-01-01}` four.
pub(crate) fn number_literals(text: &str) -> Vec<&str> {
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    let is_separator = |c: char| matches!(c, '.' | ',' | '\'' | '_' | ' ' | '\u{a0}');
    let mut literals = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].1.is_ascii_digit() {
            at += 1;
            continue;
        }
        let start = bytes[at].0;
        let mut end = at;
        while end + 1 < bytes.len() {
            let next = bytes[end + 1].1;
            if next.is_ascii_digit() {
                end += 1;
            } else if is_separator(next)
                && bytes.get(end + 2).is_some_and(|(_, c)| c.is_ascii_digit())
            {
                end += 2;
            } else {
                break;
            }
        }
        let stop = bytes.get(end + 1).map_or(text.len(), |(i, _)| *i);
        literals.push(&text[start..stop]);
        at = end + 1;
    }
    literals
}

/// Refuse a number in a model's `amount` that the books' decimal mark would
/// read differently than it reads: `$2,99` in books whose `$` is written
/// `$1,000.00` parses as $299.00, a hundred times what was meant.
/// `marks` are the decimal marks the parser applied to this text's amounts;
/// with none (every mark inferred from the literal) nothing is misread.
fn check_grouping(text: &str, marks: &[char]) -> Result<(), String> {
    if marks.is_empty() {
        return Ok(());
    }
    for literal in number_literals(text) {
        if !marks
            .iter()
            .any(|mark| ledgeline_core::Dec::parse_strict(literal, *mark).is_ok())
        {
            let shown: Vec<String> = marks.iter().map(|m| format!("'{m}'")).collect();
            return Err(format!(
                "\"{text}\" is ambiguous in these books: their decimal mark is {}, and any \
                 other separator may only group thousands in threes",
                shown.join(" or ")
            ));
        }
    }
    Ok(())
}

/// The decimal marks the parser read `amounts` (and their costs) with.
fn marks_of<'a>(amounts: impl IntoIterator<Item = &'a ledgeline_core::model::Amount>) -> Vec<char> {
    let mut marks: Vec<char> = amounts
        .into_iter()
        .flat_map(|a| {
            std::iter::once(a)
                .chain(a.cost.as_ref().map(|c| &c.amount))
                .filter_map(|a| a.style.decimal_mark)
                .collect::<Vec<_>>()
        })
        .collect();
    marks.sort_unstable();
    marks.dedup();
    marks
}

fn iso_date(text: &str) -> Result<String, String> {
    let text = text.trim();
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| format!("\"{text}\" is not a date in YYYY-MM-DD form"))
}

/// The books' commodity directives, so a model's amount is read in the
/// books' own style (decimal mark, symbol side).
fn commodity_header(journal: &Journal) -> String {
    let styles = Styles::of(journal);
    let mut header: String = journal
        .commodity_styles
        .iter()
        .map(|(commodity, style)| {
            // At least one place, so the directive carries its decimal mark:
            // `commodity $1,000` declares none, and the proposal's `$2,99`
            // was then read as 2.99 here but as 299 in the books.
            let specimen = ledgeline_core::Dec::new(1_000, 0)
                .rounded(style.precision.max(1))
                .unwrap_or(ledgeline_core::Dec::new(1_000, 0));
            format!("commodity {}\n", styles.amount(&commodity.0, specimen))
        })
        .collect();
    if let Some(mark) = journal.decimal_mark {
        header = format!("decimal-mark {mark}\n{header}");
    }
    header
}

/// What amounts are parsed against: the books' commodity directives plus any
/// the proposal declares, and the commodities that may appear.
pub(crate) struct Ctx {
    header: String,
    known: Vec<String>,
    /// Every account declared, by the books or by this proposal.
    declared: std::collections::BTreeSet<String>,
}

impl Ctx {
    fn of(books: &Journal, declared: &str) -> Self {
        let mut known: Vec<String> = books
            .commodity_styles
            .iter()
            .map(|(c, _)| c.0.clone())
            .collect();
        let mut accounts: std::collections::BTreeSet<String> =
            books.accounts.iter().map(|d| d.name.0.clone()).collect();
        if let Ok(extra) = parse_journal(
            &format!("{}\n{declared}", commodity_header(books)),
            "declared",
        ) {
            known.extend(extra.commodity_styles.iter().map(|(c, _)| c.0.clone()));
            accounts.extend(extra.accounts.iter().map(|d| d.name.0.clone()));
        }
        known.sort();
        known.dedup();
        Self {
            header: format!("{}\n{declared}\n", commodity_header(books)),
            known,
            declared: accounts,
        }
    }
}

/// Parse one transaction the model described, through the journal parser:
/// the amounts are read exactly as hledger would read them, and anything the
/// parser doesn't take is refused (never "cleaned up").
fn parse_transaction(
    ctx: &Ctx,
    date: &str,
    description: &str,
    comment: Option<&str>,
    postings: &[PostingInput],
) -> Result<Transaction, String> {
    if postings.is_empty() || postings.len() > 50 {
        return Err("a transaction needs 1 to 50 postings".to_string());
    }
    let mut text = format!(
        "{} {}",
        iso_date(date)?,
        one_line("a description", description, 300)?
    );
    if let Some(comment) = comment.filter(|c| !c.trim().is_empty()) {
        text.push_str(&format!("  ; {}", model_comment(comment)?));
    }
    text.push('\n');
    for posting in postings {
        let name = account(&posting.account)?;
        let amount = match posting.amount.as_deref().map(str::trim) {
            None | Some("") => String::new(),
            Some(amount) => {
                let amount = one_line("an amount", amount, 100)?;
                if amount.contains(['=', ';', '(', ')', '[', ']']) {
                    return Err(format!(
                        "\"{amount}\" is not an amount Ledgeline will propose"
                    ));
                }
                format!("  {amount}")
            }
        };
        let comment = match posting.comment.as_deref().map(str::trim) {
            None | Some("") => String::new(),
            Some(comment) => format!("  ; {}", model_comment(comment)?),
        };
        text.push_str(&format!("    {name}{amount}{comment}\n"));
    }
    let journal = parse_journal(&format!("{}\n{text}", ctx.header), "proposal")
        .map_err(|error| format!("that transaction doesn't parse: {error}"))?;
    let [transaction] = journal.transactions.as_slice() else {
        return Err("that text is not exactly one transaction".to_string());
    };
    // The description must be only a description: a `;` would start a
    // comment (and could carry a `date:` tag past `model_comment`), and a
    // leading `*`/`!` or `(…)` would set a status or code the proposal
    // doesn't show.
    let description = description.trim();
    if transaction.description != description
        || transaction.status != Status::Unmarked
        || !transaction.code.is_empty()
    {
        return Err(format!(
            "\"{description}\" is not a description Ledgeline will propose (no ';', and no \
             leading status mark or (code))"
        ));
    }
    for (input, parsed) in postings.iter().zip(&transaction.postings) {
        if let Some(text) = input.amount.as_deref() {
            check_grouping(text.trim(), &marks_of(&parsed.amounts))?;
        }
    }
    let known: Vec<&str> = ctx.known.iter().map(String::as_str).collect();
    for posting in &transaction.postings {
        for amount in posting.amounts.iter().chain(
            posting
                .amounts
                .iter()
                .filter_map(|a| a.cost.as_ref().map(|c| &c.amount)),
        ) {
            if amount.commodity.0.is_empty() && !known.is_empty() {
                return Err(format!(
                    "the amount {} has no commodity; write it with one, e.g. \"{}\"",
                    ledgeline_core::render_amount(amount),
                    ledgeline_core::render_amount(&ledgeline_core::model::Amount {
                        commodity: ledgeline_core::model::Commodity(known[0].to_string()),
                        ..amount.clone()
                    })
                ));
            }
            if !known.contains(&amount.commodity.0.as_str()) && !known.is_empty() {
                return Err(format!(
                    "the books have no commodity \"{}\" (they use {})",
                    amount.commodity.0,
                    known
                        .iter()
                        .map(|c| format!("\"{c}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
    }
    Ok(transaction.clone())
}

/// A transaction tag name the model may set: never `date:`/`date2:`, which
/// would date the transaction other than as the proposal shows it.
fn txn_tag_name(name: &str) -> Result<String, String> {
    match one_line("a tag name", name, 60)? {
        date if date == "date" || date == "date2" => Err(format!(
            "a {date}: tag would move the transaction's date; set the date instead"
        )),
        name => Ok(name),
    }
}

fn status(text: &str) -> Result<Status, String> {
    match text.trim() {
        "cleared" | "*" => Ok(Status::Cleared),
        "pending" | "!" => Ok(Status::Pending),
        "unmarked" | "" => Ok(Status::Unmarked),
        other => Err(format!(
            "status \"{other}\" is not cleared, pending or unmarked"
        )),
    }
}

fn edit_op(ctx: &Ctx, target: &Transaction, op: &OpInput) -> Result<EditOp, String> {
    Ok(match op {
        OpInput::SetDescription { value } => {
            EditOp::SetDescription(one_line("a description", value, 300)?)
        }
        OpInput::SetDate { value } => EditOp::SetDate(iso_date(value)?),
        OpInput::SetStatus { value } => EditOp::SetStatus(status(value)?),
        OpInput::SetPostingAccount {
            posting,
            account: name,
        } => EditOp::SetPostingAccount {
            posting: *posting,
            account: account(name)?,
        },
        OpInput::SetTag { name, value } => EditOp::SetTxnTag {
            name: txn_tag_name(name)?,
            value: value
                .as_deref()
                .map(|v| one_line("a tag value", v, 300))
                .transpose()?,
        },
        OpInput::SetComment { value } => EditOp::SetTxnComment(model_comment(value)?),
        OpInput::ReplacePostings { postings, with } => {
            let parsed = parse_transaction(ctx, &target.date, &target.description, None, with)
                .map_err(|error| format!("the replacement postings: {error}"))?;
            EditOp::ReplacePostings {
                postings: postings.clone(),
                with: parsed.postings,
            }
        }
    })
}

/// The transaction with `index`, checked against the date and description
/// the model said it has.
fn target<'j>(
    journal: &'j Journal,
    index: u32,
    date: &str,
    description: &str,
) -> Result<&'j Transaction, String> {
    let found = journal
        .transactions
        .iter()
        .find(|t| t.index == Tindex(index))
        .ok_or_else(|| format!("there is no transaction #{index}"))?;
    if found.date != date.trim() || found.description.trim() != description.trim() {
        return Err(format!(
            "transaction #{index} is \"{} {}\", not \"{} {}\"; find it again with transactions",
            found.date,
            found.description,
            date.trim(),
            description.trim()
        ));
    }
    Ok(found)
}

/// A proposal expanded into the editor's own operations.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    directives: String,
    batch: std::collections::BTreeMap<u32, Vec<EditOp>>,
    deletes: std::collections::BTreeSet<u32>,
    adds: Vec<Transaction>,
    /// Which edit (0-based) changes or deletes each transaction, and which
    /// adds each of `adds`: an error applying it names that edit.
    origin: HashMap<u32, usize>,
    add_origin: Vec<usize>,
    /// Lines outside transactions to rewrite, each with the edit (0-based)
    /// that asked: applied first, so line numbers are the files' as read.
    lines: Vec<(usize, LineChange)>,
    /// Accounts `remove_account` retires, with the edit that asked: nothing
    /// may name them once every edit is applied.
    retired: Vec<(usize, String)>,
    /// What a rename says but does not refuse for (a merged declaration kept
    /// because `alias` lines sit under it), with the edit that said it.
    warnings: Vec<(usize, String)>,
}

/// One line outside every transaction that a proposal changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LineChange {
    /// The model's own `edit_line`: `file` is relative to the books folder.
    Text {
        file: String,
        line: usize,
        old: String,
        new: String,
    },
    /// Delete or rename an `account` directive, as the core rename does
    /// ([`DeclarationChange`]).
    Declaration(DeclarationChange),
    /// Set or remove one tag on the `account` directive at `line` of the
    /// file the parse keys `key`.
    AccountTag {
        key: PathBuf,
        line: usize,
        name: String,
        value: Option<String>,
    },
}

impl Plan {
    /// Every existing transaction the plan changes or removes.
    pub(crate) fn targeted(&self) -> Vec<u32> {
        self.batch
            .keys()
            .chain(self.deletes.iter())
            .copied()
            .collect()
    }

    /// How many transactions may appear changed or new afterwards.
    pub(crate) fn changed_or_added(&self) -> usize {
        self.batch.len() + self.adds.len()
    }

    /// Claim transaction `index` for edit `edit` (0-based): one edit each.
    fn claim(&mut self, index: u32, edit: usize) -> Result<(), String> {
        if let Some(&other) = self.origin.get(&index) {
            return Err(format!(
                "transaction #{index} is also changed by edit {}; combine them into one edit",
                other + 1
            ));
        }
        self.origin.insert(index, edit);
        Ok(())
    }
}

// The rename's building blocks are the core's (`ledgeline_core::accounts::
// rename`), shared with the accounts editor's Rename: one implementation.
use ledgeline_core::accounts::rename::{
    DeclarationChange, declaration_line_edits, posting_ops, postings_naming,
};
pub(crate) use ledgeline_core::accounts::rename::{under, written};

/// Declared accounts this change leaves with nothing under them: something
/// posted to the account (or one below it) before, and nothing does after.
pub(crate) fn left_unused(base: &Journal, staged: &Journal) -> Vec<String> {
    let used = |journal: &Journal, name: &str| {
        postings_naming(journal, |account| under(account, name), &[]) > 0
    };
    let mut names: Vec<String> = staged
        .accounts
        .iter()
        .map(|d| d.name.0.clone())
        .filter(|name| used(base, name) && !used(staged, name))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The directive text for one declaration or price edit, checked by parsing.
fn directive(books: &Journal, edit: &EditInput) -> Result<Option<String>, String> {
    let text = match edit {
        EditInput::DeclareAccount {
            account: name,
            account_type,
        } => {
            let name = account(name)?;
            match account_type
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(kind) => {
                    if ledgeline_core::reports::account_types::parse_account_type_tag(kind)
                        .is_none()
                    {
                        return Err(format!("\"{kind}\" is not an account type"));
                    }
                    format!("account {name}  ; type: {kind}")
                }
                None => format!("account {name}"),
            }
        }
        EditInput::DeclareCommodity { format } => {
            let format = one_line("a commodity format", format, 100)?;
            // hledger (1.40+) refuses a commodity directive whose number has
            // no decimal mark; say so now rather than at the hledger check.
            if !format.contains(['.', ',']) {
                return Err(format!(
                    "\"{format}\" needs a decimal mark, e.g. \"1.00 HOUSE\" or \"1. HOUSE\" (hledger requires one)"
                ));
            }
            format!("commodity {format}")
        }
        EditInput::AddPrices { commodity, prices } => {
            let commodity = one_line("a commodity", commodity, 40)?;
            if commodity.is_empty()
                || commodity.contains(char::is_whitespace) && !commodity.starts_with('"')
            {
                return Err(format!(
                    "\"{commodity}\" is not a commodity symbol (quote it if it has spaces)"
                ));
            }
            if prices.is_empty() || prices.len() > 5_000 {
                return Err("give 1 to 5000 prices".to_string());
            }
            prices
                .iter()
                .map(|p| {
                    Ok(format!(
                        "P {} {commodity} {}",
                        iso_date(&p.date)?,
                        one_line("a price", &p.price, 100)?
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?
                .join("\n")
        }
        _ => return Ok(None),
    };
    parse_journal(
        &format!("{}\n{text}\n", commodity_header(books)),
        "directive",
    )
    .map_err(|error| {
        format!(
            "\"{}\" doesn't parse: {error}",
            text.lines().next().unwrap_or("")
        )
    })?;
    Ok(Some(text))
}

/// Every price is in a currency the books (or this proposal) have, and not in
/// the commodity it prices. A bare `410000` parses, but hledger's commodity
/// check refuses it later, far from the cause; this says so up front. Prices
/// that don't parse were already reported by [`directive`].
fn price_currencies(ctx: &Ctx, commodity: &str, prices: &[PriceInput]) -> Result<(), String> {
    let commodity = commodity.trim();
    let text: String = prices
        .iter()
        .map(|p| format!("P {} {commodity} {}\n", p.date.trim(), p.price.trim()))
        .collect();
    let Ok(parsed) = parse_journal(&format!("{}\n{text}", ctx.header), "prices") else {
        return Ok(());
    };
    let currencies: Vec<&str> = ctx
        .known
        .iter()
        .map(String::as_str)
        .filter(|c| !c.is_empty() && c.trim_matches('"') != commodity.trim_matches('"'))
        .collect();
    // The header holds this proposal's directives, these prices among them:
    // only the copies parsed last are this edit's.
    let ours: Vec<_> = parsed
        .prices
        .iter()
        .skip(parsed.prices.len().saturating_sub(prices.len()))
        .collect();
    for (input, parsed) in prices.iter().zip(&ours) {
        check_grouping(input.price.trim(), &marks_of([&parsed.price()]))?;
    }
    let problems: Vec<String> = ours
        .iter()
        .filter_map(|p| {
            let owned = p.price();
            let price = &owned;
            let named = price.commodity.0.as_str();
            let shown = ledgeline_core::render_amount(price);
            if named.is_empty() {
                // Books with no currencies at all may price in bare numbers.
                let currency = currencies.first()?;
                Some(format!(
                    "the price {shown} for {commodity} on {} has no currency; write it with one, e.g. \"{}\"",
                    p.date(),
                    ledgeline_core::render_amount(&ledgeline_core::model::Amount {
                        commodity: ledgeline_core::model::Commodity((*currency).to_string()),
                        ..price.clone()
                    })
                ))
            } else if named.trim_matches('"') == commodity.trim_matches('"') {
                Some(format!(
                    "the price {shown} on {} prices {commodity} in itself; give its value in a currency ({})",
                    p.date(),
                    currencies.join(", ")
                ))
            } else if !currencies.is_empty() && !currencies.contains(&named) {
                Some(format!(
                    "the price {shown} on {} is in \"{named}\", which the books don't have (they use {})",
                    p.date(),
                    currencies.join(", ")
                ))
            } else {
                None
            }
        })
        .collect();
    if problems.is_empty() {
        return Ok(());
    }
    let more = problems.len().saturating_sub(3);
    let mut message = problems.into_iter().take(3).collect::<Vec<_>>().join("; ");
    if more > 0 {
        message.push_str(&format!("; and {more} more"));
    }
    Err(message)
}

/// The running balance of `accounts` (and below), in one commodity, after
/// each transaction in date order: `index → balance`.
fn running_values(
    books: &Journal,
    accounts: &[String],
) -> Result<HashMap<u32, (String, ledgeline_core::Dec)>, String> {
    let mut order: Vec<&Transaction> = books.transactions.iter().collect();
    order.sort_by(|a, b| a.date.cmp(&b.date).then(a.index.0.cmp(&b.index.0)));
    let mut total: Option<(String, ledgeline_core::Dec)> = None;
    let mut out = HashMap::new();
    for txn in order {
        for posting in txn
            .postings
            .iter()
            .filter(|p| accounts.iter().any(|a| under(&p.account.0, a)))
        {
            for amount in &posting.amounts {
                total = Some(match total.take() {
                    None => (amount.commodity.0.clone(), amount.quantity),
                    Some((commodity, sum)) if commodity == amount.commodity.0 => (
                        commodity,
                        sum.add(amount.quantity)
                            .map_err(|_| "a running value overflowed".to_string())?,
                    ),
                    Some((commodity, _)) => {
                        return Err(format!(
                            "those accounts hold both {commodity} and {}; prices need one commodity",
                            amount.commodity.0
                        ));
                    }
                });
            }
        }
        if let Some(value) = &total {
            out.insert(txn.index.0, value.clone());
        }
    }
    Ok(out)
}

fn expand_bulk(
    books: &Journal,
    ctx: &Ctx,
    (query, op): (&str, &BulkOp),
    edit: usize,
    plan: &mut Plan,
) -> Result<(), String> {
    let parsed = ledgeline_core::query::Query::parse(query);
    if let Some(reason) = parsed.unsupported() {
        return Err(format!("the query \"{query}\" can't be used: {reason}"));
    }
    if !parsed.rows().is_empty() {
        return Err(format!(
            "the query \"{query}\" can't be used: change: and balance: test a report's rows, \
             not transactions"
        ));
    }
    // Each posting with the tags its account declarations give it, so `tag:`
    // and `type:` see what hledger's `print` query sees.
    let account_tags = ledgeline_core::wire::account_tag_map(&books.accounts);
    let matched: Vec<&Transaction> = books
        .transactions
        .iter()
        .filter(|txn| {
            txn.postings.iter().any(|p| {
                parsed.matches(txn, p, &|p: &ledgeline_core::model::Posting| {
                    ledgeline_core::wire::inherited_account_tags(&p.account, &account_tags)
                })
            })
        })
        .collect();
    if matched.is_empty() {
        return Err(format!("the query \"{query}\" matches no transactions"));
    }
    if matched.len() > MAX_BULK {
        return Err(format!(
            "the query matches {} transactions; at most {MAX_BULK}",
            matched.len()
        ));
    }
    match op {
        BulkOp::RenameAccount { from, to } => {
            let (from, to) = (account(from)?, account(to)?);
            for txn in &matched {
                let ops: Vec<EditOp> = posting_ops(txn, &from, &to);
                if !ops.is_empty() {
                    plan.claim(txn.index.0, edit)?;
                    plan.batch.insert(txn.index.0, ops);
                }
            }
            redeclare(books, ctx, (&from, &to), edit, plan)?;
        }
        BulkOp::SetTag { name, value } => {
            let op = EditOp::SetTxnTag {
                name: txn_tag_name(name)?,
                value: value
                    .as_deref()
                    .map(|v| one_line("a tag value", v, 300))
                    .transpose()?,
            };
            for txn in &matched {
                plan.claim(txn.index.0, edit)?;
                plan.batch.insert(txn.index.0, vec![op.clone()]);
            }
        }
        BulkOp::Delete => {
            for txn in &matched {
                plan.claim(txn.index.0, edit)?;
                plan.deletes.insert(txn.index.0);
            }
        }
        BulkOp::MoveAmountIntoPrice {
            commodity,
            value_accounts,
            units,
        } => {
            let commodity = one_line("a commodity", commodity, 40)?;
            if !ctx.known.contains(&commodity) {
                return Err(format!(
                    "declare the commodity \"{commodity}\" first (declare_commodity)"
                ));
            }
            let accounts = value_accounts
                .iter()
                .map(|a| account(a))
                .collect::<Result<Vec<_>, _>>()?;
            if accounts.is_empty() {
                return Err("name the accounts whose running balance is the value".to_string());
            }
            let units = units.unwrap_or(1).max(1);
            let values = running_values(books, &accounts)?;
            let styles = Styles::of(books);
            let mut prices: std::collections::BTreeMap<String, String> =
                std::collections::BTreeMap::new();
            for txn in &matched {
                let (value_commodity, value) = values.get(&txn.index.0).ok_or_else(|| {
                    format!("transaction #{} comes before any value", txn.index.0)
                })?;
                let price = value
                    .div_int(units)
                    .map_err(|_| "a price overflowed".to_string())?;
                plan.claim(txn.index.0, edit)?;
                plan.deletes.insert(txn.index.0);
                // The last revaluation of a day wins, as it would in hledger.
                prices.insert(txn.date.clone(), styles.amount(value_commodity, price));
            }
            let lines: Vec<String> = prices
                .into_iter()
                .map(|(date, price)| format!("P {date} {commodity} {price}"))
                .collect();
            plan.directives.push_str(&format!("{}\n", lines.join("\n")));
        }
    }
    Ok(())
}

/// The declarations a bulk rename from `from` to `to` changes, after its
/// postings are planned: the core's [`ledgeline_core::accounts::rename::redeclare`]
/// over the transactions this edit renamed.
fn redeclare(
    books: &Journal,
    ctx: &Ctx,
    (from, to): (&str, &str),
    edit: usize,
    plan: &mut Plan,
) -> Result<(), String> {
    let renamed: Vec<u32> = plan
        .origin
        .iter()
        .filter(|(_, n)| **n == edit)
        .map(|(index, _)| *index)
        .collect();
    let redeclared =
        ledgeline_core::accounts::rename::redeclare(books, &ctx.declared, (from, to), &renamed);
    // A merge whose tags disagree (`type:`) is refused, as the editor's
    // Rename refuses it.
    if !redeclared.conflicts.is_empty() {
        return Err(redeclared.conflicts.join("; "));
    }
    // What it says but doesn't refuse for, the editor's Rename shows too.
    plan.warnings.extend(
        redeclared
            .warnings
            .into_iter()
            .map(|warning| (edit, warning)),
    );
    plan.lines.extend(
        redeclared
            .changes
            .into_iter()
            .map(|change| (edit, LineChange::Declaration(change))),
    );
    plan.directives.push_str(&redeclared.directives);
    Ok(())
}

/// Expand `edits` against `books` into editor operations, checking each.
/// Every edit is checked; the error lists each one that is wrong.
pub(crate) fn expand(books: &Journal, edits: &[&EditInput]) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let mut problems: Vec<String> = Vec::new();
    let total = edits.len();
    let entry = |n: usize, error: String| format!("edit {} of {total}: {error}", n + 1);
    // Declarations first: later edits may use what they declare.
    match undeclared_tags(books, edits) {
        Ok(text) => plan.directives.push_str(&text),
        Err(found) => problems.extend(found),
    }
    for (n, edit) in edits.iter().enumerate() {
        match directive(books, edit) {
            Ok(Some(text)) => {
                plan.directives.push_str(&text);
                plan.directives.push('\n');
            }
            Ok(None) => {}
            Err(error) => problems.push(entry(n, error)),
        }
    }
    let ctx = Ctx::of(books, &plan.directives);
    for (n, edit) in edits.iter().enumerate() {
        let result = match edit {
            EditInput::EditTransaction {
                index,
                date,
                description,
                ops,
            } => target(books, *index, date, description).and_then(|found| {
                if ops.is_empty() {
                    return Err("no ops".to_string());
                }
                let ops = ops
                    .iter()
                    .enumerate()
                    .map(|(at, op)| {
                        edit_op(&ctx, found, op).map_err(|error| format!("op {}: {error}", at + 1))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                plan.claim(*index, n)?;
                plan.batch.insert(*index, ops);
                Ok(())
            }),
            EditInput::DeleteTransaction {
                index,
                date,
                description,
            } => target(books, *index, date, description).and_then(|_| {
                plan.claim(*index, n)?;
                plan.deletes.insert(*index);
                Ok(())
            }),
            EditInput::AddTransaction {
                date,
                description,
                postings,
                comment,
            } => parse_transaction(&ctx, date, description, comment.as_deref(), postings).map(
                |transaction| {
                    plan.adds.push(transaction);
                    plan.add_origin.push(n);
                },
            ),
            EditInput::Bulk { query, op } => expand_bulk(books, &ctx, (query, op), n, &mut plan),
            EditInput::AddPrices { commodity, prices } => price_currencies(&ctx, commodity, prices),
            EditInput::DeclareAccount { .. } | EditInput::DeclareCommodity { .. } => Ok(()),
            EditInput::SetAccountTag {
                account: name,
                name: tag,
                value,
            } => account(name).and_then(|name| {
                let (tag, value) = account_tag(tag, value.as_deref())?;
                // An undeclared account was declared above, tags and all.
                if let Some(decl) = books.accounts.iter().find(|d| d.name.0 == name) {
                    plan.lines.push((
                        n,
                        LineChange::AccountTag {
                            key: decl.source_file.clone(),
                            line: decl.position.line as usize,
                            name: tag,
                            value,
                        },
                    ));
                }
                Ok(())
            }),
            EditInput::RemoveAccount { account: name } => account(name).and_then(|name| {
                let found: Vec<_> = books
                    .accounts
                    .iter()
                    .filter(|d| d.name.0 == name)
                    .collect();
                if found.is_empty() {
                    return Err(format!(
                        "no account directive declares {name}; the accounts tool lists the declared ones"
                    ));
                }
                for decl in found {
                    plan.lines.push((
                        n,
                        LineChange::Declaration(DeclarationChange::Undeclare {
                            key: decl.source_file.clone(),
                            line: decl.position.line as usize,
                            account: name.clone(),
                        }),
                    ));
                }
                plan.retired.push((n, name));
                Ok(())
            }),
            EditInput::EditLine {
                file,
                line,
                old,
                new,
            } => (|| {
                let file = one_line("a file", file, 300)?;
                if file.is_empty() || *line == 0 {
                    return Err("name the file (from list_files) and a line number from 1".to_string());
                }
                plan.lines.push((
                    n,
                    LineChange::Text {
                        file,
                        line: *line,
                        old: raw_line("the old line", old)?,
                        new: raw_line("the new line", new)?,
                    },
                ));
                Ok(())
            })(),
        };
        if let Err(error) = result {
            problems.push(entry(n, error));
        }
    }
    if problems.is_empty() {
        Ok(plan)
    } else {
        Err(input::listed(problems))
    }
}

/// What a person (or model) would call edit `n` of `edits`: its kind and
/// the transaction it names.
fn label(edits: &[&EditInput], n: usize, books: &Journal) -> String {
    let named = |index: u32| {
        books
            .transactions
            .iter()
            .find(|t| t.index == Tindex(index))
            .map(|t| format!(" #{index} {} \"{}\"", t.date, t.description))
            .unwrap_or_default()
    };
    let what = match edits.get(n) {
        Some(EditInput::EditTransaction { index, .. }) => {
            format!("edit_transaction{}", named(*index))
        }
        Some(EditInput::DeleteTransaction { index, .. }) => {
            format!("delete_transaction{}", named(*index))
        }
        Some(EditInput::AddTransaction {
            date, description, ..
        }) => format!("add_transaction {date} \"{description}\""),
        Some(EditInput::Bulk { query, .. }) => format!("bulk \"{query}\""),
        Some(EditInput::DeclareAccount { .. }) => "declare_account".to_string(),
        Some(EditInput::DeclareCommodity { .. }) => "declare_commodity".to_string(),
        Some(EditInput::AddPrices { .. }) => "add_prices".to_string(),
        Some(EditInput::RemoveAccount { account }) => format!("remove_account {account}"),
        Some(EditInput::EditLine { file, line, .. }) => format!("edit_line {file}:{line}"),
        Some(EditInput::SetAccountTag { account, name, .. }) => {
            format!("set_account_tag {account} {name}")
        }
        None => "an edit".to_string(),
    };
    format!("edit {} of {} ({what})", n + 1, edits.len())
}

/// `error` (from applying edit `n`) introduced by the edit's label.
fn attributed(
    edits: &[&EditInput],
    n: usize,
    books: &Journal,
    error: impl std::fmt::Display,
) -> String {
    let others = if edits.len() > 1 {
        " The other edits had no problems up to this one; change only this one."
    } else {
        ""
    };
    format!("{}: {error}.{others}", label(edits, n, books))
}

/// `error` applying the plan to transaction `index`, attributed to the edit
/// that named it (a bulk edit's error also says which transaction).
fn in_transaction(
    plan: &Plan,
    edits: &[&EditInput],
    books: &Journal,
    index: u32,
    error: &dyn std::fmt::Display,
) -> String {
    match plan.origin.get(&index) {
        Some(&n) if matches!(edits.get(n), Some(EditInput::Bulk { .. })) => {
            attributed(edits, n, books, format!("transaction #{index}: {error}"))
        }
        Some(&n) => attributed(edits, n, books, error),
        None => format!("transaction #{index}: {error}"),
    }
}

/// [`apply_edits`], then, when `keep_sorted` (the `autoSortJournal`
/// preference), every file the edits changed put back in date order. Staging
/// and approving both come through here, so the reorder is in the diff the
/// user reviews and in the bytes approval checks against it.
///
/// Additions are placed date-ordered already; this is what also moves a
/// transaction whose date an edit changed, and what keeps a file that was out
/// of order before the proposal from staying that way.
pub(crate) fn apply_and_sort(
    editor: &mut JournalEditor,
    edits: &[&EditInput],
    keep_sorted: bool,
) -> Result<Plan, String> {
    let plan = apply_edits(editor, edits)?;
    // Nothing the assistant writes may reach a shared file outside the books'
    // folder (#157): an edit or deletion of a transaction that lives there is
    // refused here, at staging, so it can never be approved.
    editor
        .check_within_folder()
        .map_err(|error| error.to_string())?;
    if keep_sorted {
        let changed = editor.dirty_sources();
        editor
            .sort_sources(&changed)
            .map_err(|error| format!("putting the changed files back in date order: {error}"))?;
    }
    Ok(plan)
}

/// Apply `edits` to `editor` (a clone when staging, the real one when
/// approving): directives, then edits, then deletions from the last index
/// down, then additions in date order. On error the editor may hold some of
/// the edits; callers discard it. Returns the plan applied.
pub(crate) fn apply_edits(
    editor: &mut JournalEditor,
    edits: &[&EditInput],
) -> Result<Plan, String> {
    let books = editor.journal().clone();
    let plan = expand(&books, edits)?;
    apply_lines(editor, &plan, edits, &books)?;
    editor
        .append_directives(&plan.directives)
        .map_err(|error| format!("the declarations and prices: {error}"))?;
    if !plan.batch.is_empty() {
        let indices: Vec<Tindex> = plan.batch.keys().map(|&i| Tindex(i)).collect();
        let fingerprints = editor.transaction_fingerprints(&indices);
        let batch: Vec<_> = plan
            .batch
            .iter()
            .zip(fingerprints)
            .map(|((index, ops), fingerprint)| {
                fingerprint
                    .map(|fingerprint| (Tindex(*index), fingerprint, ops.clone()))
                    .ok_or_else(|| format!("there is no transaction #{index}"))
            })
            .collect::<Result<_, _>>()?;
        editor.apply_batch(&batch).map_err(|error| match error {
            ledgeline_core::EditError::BulkTransaction { index, source } => {
                let index = batch.get(index).map_or(0, |(t, _, _)| t.0);
                in_transaction(&plan, edits, &books, index, &source)
            }
            // A new imbalance is found journal-wide, by date: name the edit
            // when only one of them changes a transaction on that date.
            ledgeline_core::EditError::Unbalanced(ref imbalance) => {
                let on_date: Vec<u32> = plan
                    .batch
                    .keys()
                    .copied()
                    .filter(|&index| {
                        books.transactions.iter().any(|t| {
                            t.index == Tindex(index) && Some(&t.date) == imbalance.date.as_ref()
                        })
                    })
                    .collect();
                match on_date.as_slice() {
                    [index] => in_transaction(&plan, edits, &books, *index, &error),
                    _ => error.to_string(),
                }
            }
            other => other.to_string(),
        })?;
    }
    for index in plan.deletes.iter().rev() {
        editor
            .delete_transaction(Tindex(*index))
            .map_err(|error| in_transaction(&plan, edits, &books, *index, &error))?;
    }
    let mut adds: Vec<(&Transaction, usize)> = plan
        .adds
        .iter()
        .zip(plan.add_origin.iter().copied())
        .collect();
    adds.sort_by(|(a, _), (b, _)| a.date.cmp(&b.date));
    for (transaction, n) in adds {
        editor
            .add_transaction(transaction, InsertPosition::DateOrdered)
            .map_err(|error| attributed(edits, n, &books, error))?;
    }
    for (n, name) in &plan.retired {
        let left = postings_naming(editor.journal(), |a| under(a, name), &[]);
        if left > 0 {
            return Err(attributed(
                edits,
                *n,
                &books,
                format!(
                    "{left} posting(s) would still use {name} or an account under it; move or remove them in this proposal too (e.g. a bulk rename_account), or keep the declaration"
                ),
            ));
        }
    }
    Ok(plan)
}

#[cfg(test)]
use ledgeline_core::accounts::rename::declared_name;
use ledgeline_core::accounts::rename::line_of;

/// One file's line edits, each with the edit (0-based) that asked for it.
type FileLines = (VaultPath, Vec<(usize, ledgeline_core::LineEdit)>);

/// The plan's line changes, as the editor's line edits, file by file.
fn line_edits(editor: &mut JournalEditor, plan: &Plan) -> Result<Vec<FileLines>, (usize, String)> {
    let mut by_file: Vec<FileLines> = Vec::new();
    for (at, (n, change)) in plan.lines.iter().enumerate() {
        let n = *n;
        // Tag changes to one directive are made together, at the first: two
        // edits of the same line would be refused as naming it twice.
        if let LineChange::AccountTag { key, line, .. } = change
            && plan.lines[..at].iter().any(|(_, earlier)| {
                matches!(earlier, LineChange::AccountTag { key: k, line: l, .. } if k == key && l == line)
            })
        {
            continue;
        }
        let fail = |message: String| (n, message);
        let (path, line) = match change {
            LineChange::Text { file, line, .. } => {
                let id = file.trim().trim_start_matches("./");
                let root = editor.main().parent().unwrap_or_default();
                let path = root
                    .join(id)
                    .ok()
                    .filter(|path| editor.source_path(&editor.vault().key(path)).as_ref() == Some(path))
                    .ok_or_else(|| {
                        fail(format!(
                            "\"{id}\" is not one of the books' journal files; list_files marks the included ones"
                        ))
                    })?;
                (path, *line)
            }
            LineChange::AccountTag { key, line, .. } => {
                let path = editor.source_path(key).ok_or_else(|| {
                    fail("that account's directive isn't in one of the books' files".to_string())
                })?;
                (path, *line)
            }
            LineChange::Declaration(change) => {
                let line = match change {
                    DeclarationChange::Undeclare { line, .. }
                    | DeclarationChange::Redeclare { line, .. }
                    | DeclarationChange::Enrich { line, .. } => line,
                };
                let path = editor.source_path(change.key()).ok_or_else(|| {
                    fail("that declaration's file isn't one of the books'".to_string())
                })?;
                (path, *line)
            }
        };
        let text = editor
            .source_text(&path)
            .map_err(|error| fail(error.to_string()))?;
        let current = line_of(&text, line).unwrap_or_default().to_string();
        let mut found: Vec<ledgeline_core::LineEdit> = Vec::new();
        match change {
            LineChange::Text { old, new, .. } => found.push(ledgeline_core::LineEdit {
                line,
                // A model's copy may lose trailing spaces; the rest must match.
                expected: if current.trim_end() == old.trim_end() {
                    current.clone()
                } else {
                    old.clone()
                },
                replacement: (!new.trim().is_empty()).then(|| new.clone()),
            }),
            LineChange::Declaration(change) => {
                found.extend(declaration_line_edits(&text, change).map_err(fail)?);
            }
            LineChange::AccountTag { key, .. } => {
                let wanted = directive_tags(plan, key, line);
                found.extend(ledgeline_core::accounts::tags::directive_tag_edits(
                    &text, line, &wanted,
                ));
            }
        }
        let entry = match by_file.iter().position(|(p, _)| *p == path) {
            Some(at) => &mut by_file[at].1,
            None => {
                by_file.push((path, Vec::new()));
                &mut by_file.last_mut().expect("just pushed").1
            }
        };
        entry.extend(found.into_iter().map(|edit| (n, edit)));
    }
    Ok(by_file)
}

/// Every tag the plan sets or removes on the directive at `line` of `key`,
/// in the order first named; a tag named twice takes the later value.
fn directive_tags<'a>(plan: &'a Plan, key: &Path, line: usize) -> Vec<(&'a str, Option<&'a str>)> {
    let mut wanted: Vec<(&str, Option<&str>)> = Vec::new();
    for (_, change) in &plan.lines {
        let LineChange::AccountTag {
            key: k,
            line: l,
            name,
            value,
        } = change
        else {
            continue;
        };
        if k.as_path() != key || *l != line {
            continue;
        }
        match wanted.iter_mut().find(|(n, _)| *n == name.as_str()) {
            Some(slot) => slot.1 = value.as_deref(),
            None => wanted.push((name.as_str(), value.as_deref())),
        }
    }
    wanted
}

/// Apply the plan's line changes, all of one file's together (their line
/// numbers are the file's as read).
fn apply_lines(
    editor: &mut JournalEditor,
    plan: &Plan,
    edits: &[&EditInput],
    books: &Journal,
) -> Result<(), String> {
    let by_file =
        line_edits(editor, plan).map_err(|(n, error)| attributed(edits, n, books, error))?;
    for (path, changes) in by_file {
        let lines: Vec<ledgeline_core::LineEdit> =
            changes.iter().map(|(_, edit)| edit.clone()).collect();
        editor.edit_lines(&path, &lines).map_err(|error| {
            let culprit = match &error {
                ledgeline_core::EditError::LineRefused { line, .. } => changes
                    .iter()
                    .find(|(_, edit)| edit.line == *line)
                    .map(|(n, _)| *n),
                _ => None,
            };
            match culprit {
                Some(n) => attributed(edits, n, books, &error),
                None => format!("the line edits in {path}: {error}"),
            }
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Staging and checks
// ---------------------------------------------------------------------------

/// One file a proposal changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileChange {
    /// Relative to the books folder, for display.
    pub(crate) id: String,
    #[serde(skip)]
    pub(crate) path: VaultPath,
    #[serde(skip)]
    pub(crate) before: String,
    #[serde(skip)]
    pub(crate) after: String,
    /// Unified diff, three lines of context.
    pub(crate) diff: String,
}

/// One `include` line a proposal adds or removes — a change to WHICH files
/// the books are read from, which the approval card warns about in full
/// before it lets the user approve (#157). A changed include is one removed
/// and one added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncludeChange {
    /// The file the line is in, as [`FileChange::id`] shows it.
    pub(crate) file: String,
    /// `"added"` or `"removed"`.
    pub(crate) change: &'static str,
    /// The line, trimmed (`include ../shared/rules.journal`).
    pub(crate) line: String,
}

/// Whether `line` is an `include` directive (hledger also reads `!include`).
fn is_include_line(line: &str) -> bool {
    let line = line.trim_start();
    line.strip_prefix("include")
        .or_else(|| line.strip_prefix("!include"))
        .is_some_and(|rest| rest.starts_with([' ', '\t']))
}

/// Every `include` line `files` add or remove, compared as a multiset per
/// file so moving a line is no change. Today no edit kind writes an include
/// ([`EditInput::EditLine`] refuses one); this is the backstop that makes any
/// future one impossible to approve unseen.
pub(crate) fn include_changes(files: &[FileChange]) -> Vec<IncludeChange> {
    let counts = |text: &str| {
        text.lines().filter(|line| is_include_line(line)).fold(
            HashMap::<String, i64>::new(),
            |mut counts, line| {
                *counts.entry(line.trim().to_string()).or_insert(0) += 1;
                counts
            },
        )
    };
    let mut changes: Vec<IncludeChange> = files
        .iter()
        .flat_map(|file| {
            let before = counts(&file.before);
            let after = counts(&file.after);
            let lines: std::collections::BTreeSet<&String> =
                before.keys().chain(after.keys()).collect();
            lines
                .into_iter()
                .flat_map(|line| {
                    let delta = after.get(line).copied().unwrap_or(0)
                        - before.get(line).copied().unwrap_or(0);
                    let change = if delta > 0 { "added" } else { "removed" };
                    std::iter::repeat_n(
                        IncludeChange {
                            file: file.id.clone(),
                            change,
                            line: line.clone(),
                        },
                        usize::try_from(delta.unsigned_abs()).unwrap_or(0),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    changes.sort_by(|a, b| (&a.file, a.change, &a.line).cmp(&(&b.file, b.change, &b.line)));
    changes
}

/// One check's outcome. `ok: None` = not run (and doesn't block).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Check {
    pub(crate) name: String,
    pub(crate) ok: Option<bool>,
    pub(crate) detail: String,
    /// Declared by the proposal (vs. built in).
    pub(crate) declared: bool,
    /// Advice, not a check: never blocks approval (`ok` is `None`).
    pub(crate) note: bool,
}

/// A staged proposal: what it would write and what the checks found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Staged {
    pub(crate) files: Vec<FileChange>,
    pub(crate) checks: Vec<Check>,
    /// What the books were when staged: approval refuses if they changed.
    pub(crate) base: String,
    /// The edits staged (indices into the proposal's edits).
    pub(crate) selection: Vec<usize>,
}

impl Staged {
    /// No check failed, and something changes.
    pub(crate) fn approvable(&self) -> bool {
        !self.files.is_empty() && self.checks.iter().all(|check| check.ok != Some(false))
    }
}

/// Why staging stopped before checks: the edits themselves are wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StageError {
    #[error("{0}")]
    Edits(String),
    #[error("{0}")]
    Unavailable(String),
}

pub(crate) use ledgeline_core::accounts::rename::base_token;

/// The server's editor, cloned under its lock.
pub(crate) fn current_editor(state: &Host) -> Result<JournalEditor, StageError> {
    let mut guard = state
        .lock_editor()
        .map_err(|e| StageError::Unavailable(e.to_string()))?;
    crate::host::bound(&**state, &mut guard)
        .map(|editor| editor.clone())
        .map_err(|_| StageError::Unavailable("these books can't be edited here".to_string()))
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Every transaction's source text, as a multiset of hashes.
fn transaction_texts(editor: &JournalEditor) -> HashMap<u64, i64> {
    editor
        .journal()
        .transactions
        .iter()
        .fold(HashMap::new(), |mut counts, t| {
            if let Some(text) = editor.transaction_source(t.index) {
                *counts.entry(text_hash(&text)).or_insert(0) += 1;
            }
            counts
        })
}

/// Built-in check 2: only the proposal's own transactions changed.
fn untouched_check(base: &JournalEditor, staged: &JournalEditor, plan: &Plan) -> Check {
    let targeted: HashMap<u64, i64> = plan
        .targeted()
        .into_iter()
        .filter_map(|index| base.transaction_source(Tindex(index)))
        .fold(HashMap::new(), |mut counts, text| {
            *counts.entry(text_hash(&text)).or_insert(0) += 1;
            counts
        });
    let changed_or_added = plan.changed_or_added();
    let (old, new) = (transaction_texts(base), transaction_texts(staged));
    let removed: Vec<(u64, i64)> = old
        .iter()
        .map(|(hash, count)| (*hash, count - new.get(hash).copied().unwrap_or(0)))
        .filter(|(_, count)| *count > 0)
        .collect();
    let added: i64 = new
        .iter()
        .map(|(hash, count)| count - old.get(hash).copied().unwrap_or(0))
        .filter(|count| *count > 0)
        .sum();
    let stray = removed
        .iter()
        .any(|(hash, count)| targeted.get(hash).copied().unwrap_or(0) < *count);
    let ok = !stray && added <= i64::try_from(changed_or_added).unwrap_or(i64::MAX);
    Check {
        name: "Only the proposed transactions change".to_string(),
        ok: Some(ok),
        detail: if ok {
            String::new()
        } else {
            "a transaction the proposal doesn't name would change".to_string()
        },
        declared: false,
        note: false,
    }
}

/// Write every source file of `editor`'s journal (its buffers, else the
/// vault's bytes) under `dir`, keeping their paths; returns the main file.
fn materialize(editor: &JournalEditor, dir: &Path) -> Result<PathBuf, String> {
    let vault = editor.vault();
    for (path, _) in editor.source_fingerprints() {
        // A file outside the books' folder has no place in the copy (its
        // spelling climbs out of `dir`), and hledger would read the real one.
        if path.is_outside() || path.to_native(dir).strip_prefix(dir).is_err() {
            return Err(format!(
                "the books include {path}, outside the journal folder, so hledger's checks \
                 can't run on a copy of them"
            ));
        }
        let text = match editor.file_text(path) {
            Some(text) => text.into_bytes(),
            None => vault
                .read(path)
                .map_err(|_| format!("{path} could not be read"))?,
        };
        if let Some(include) = include_outside(&String::from_utf8_lossy(&text)) {
            return Err(format!(
                "{path} includes {include} by an absolute path, so hledger would check the \
                 file on disk rather than the proposed copy"
            ));
        }
        let target = path.to_native(dir);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| "a scratch folder could not be made".to_string())?;
        }
        std::fs::write(&target, text)
            .map_err(|_| "a scratch file could not be written".to_string())?;
    }
    Ok(editor.main().to_native(dir))
}

/// The first `include` in `text` whose path is absolute or starts with `~`.
/// The scratch copies keep include paths as written, so such an include
/// would make hledger read the real file instead of the copy.
fn include_outside(text: &str) -> Option<&str> {
    const READERS: &[&str] = &[
        "journal",
        "timeclock",
        "timedot",
        "csv",
        "ssv",
        "tsv",
        "rules",
    ];
    text.lines().find_map(|line| {
        let rest = line
            .strip_prefix("include")
            .or_else(|| line.strip_prefix("!include"))?;
        if !rest.starts_with([' ', '\t']) {
            return None;
        }
        let target = rest.trim();
        let path = target
            .split_once(':')
            .filter(|(reader, _)| READERS.contains(reader))
            .map_or(target, |(_, path)| path);
        // A leading separator escapes the scratch copy even where it isn't
        // "absolute": `/books/x.journal` on Windows is the current drive's root.
        (path.starts_with(['~', '/', '\\']) || Path::new(path).is_absolute()).then_some(target)
    })
}

/// hledger, a scratch copy of the books before and after, and a way to run
/// one command on either.
struct Trees {
    hledger: ledgeline_core::hledger::Hledger,
    _scratch: tempfile::TempDir,
    old: PathBuf,
    new: PathBuf,
    scratch_root: PathBuf,
}

impl Trees {
    fn new(state: &Host, base: &JournalEditor, staged: &JournalEditor) -> Result<Self, String> {
        // Rules Ledgeline didn't read may hold a command, which hledger would run.
        if [base, staged]
            .iter()
            .any(|editor| editor.journal().unsafe_for_hledger().is_some())
        {
            return Err("the books include CSV data that Ledgeline doesn't read".to_string());
        }
        let hledger = state
            .resolve_hledger()
            .map_err(|_| "hledger isn't available".to_string())?;
        let scratch = tempfile::Builder::new()
            .prefix("ledgeline-proposal-")
            .tempdir_in(&state.app_dirs().temp_dir)
            .map_err(|_| "a scratch folder could not be made".to_string())?;
        let old = materialize(base, &scratch.path().join("before"))?;
        let new = materialize(staged, &scratch.path().join("after"))?;
        let scratch_root = scratch.path().to_path_buf();
        Ok(Self {
            hledger,
            _scratch: scratch,
            old,
            new,
            scratch_root,
        })
    }

    /// `hledger ARGS -f <tree>` on the old and the new tree.
    fn run(
        &self,
        args: &[String],
    ) -> Result<
        (
            ledgeline_core::hledger::Output,
            ledgeline_core::hledger::Output,
        ),
        String,
    > {
        let run = |main: &Path| {
            let mut argv: Vec<String> = args.to_vec();
            argv.push("-f".to_string());
            argv.push(main.to_string_lossy().into_owned());
            self.hledger
                .invoke(&argv)
                .run()
                .map_err(|error| error.to_string())
        };
        Ok((run(&self.old)?, run(&self.new)?))
    }

    /// hledger's message with the scratch paths taken out.
    fn tidy(&self, text: &str) -> String {
        let text = text.replace(&*self.scratch_root.join("before").to_string_lossy(), "");
        let text = text.replace(&*self.scratch_root.join("after").to_string_lossy(), "");
        super::tools::clip(text.trim(), 1_500).0
    }
}

/// Built-in check 4: hledger's own checks, before and after.
fn hledger_checks(trees: &Trees) -> Vec<Check> {
    HledgerCommand::ALL
        .into_iter()
        .map(|command| {
            let args: Vec<String> = command.args().iter().map(|arg| arg.to_string()).collect();
            let (ok, detail) = match trees.run(&args) {
                Err(error) => (None, format!("not run: {error}")),
                Ok((before, after)) => match (before.success(), after.success()) {
                    (_, true) => (Some(true), String::new()),
                    (true, false) => (Some(false), trees.tidy(&after.stderr_lossy())),
                    (false, false) => (None, ALREADY_FAILING.to_string()),
                },
            };
            hledger_check(command, ok, detail)
        })
        .collect()
}

/// Built-in check 4 with no hledger to run (iOS) or no scratch copy to run
/// it on: the same three commands, answered from the parsed journals before
/// and after ([`ledgeline_core::hledger_check`]), by the same rule. A command
/// the native checks can't answer exactly after the change is not run, never
/// passed. One that can't be answered before but fails after fails the
/// proposal: the failure is certain, and nothing shows it was already there.
fn native_hledger_checks(
    base: &JournalEditor,
    staged: &JournalEditor,
    root: Option<&VaultPath>,
) -> Vec<Check> {
    use ledgeline_core::hledger_check::{Outcome, Problem, check_journal};
    // `assert` directives' relative dates resolve against today, as on
    // hledger's clock.
    let today = super::tools::data::today().format("%Y-%m-%d").to_string();
    let before = check_journal(base.journal(), &today, base);
    let after = check_journal(staged.journal(), &today, staged);
    HledgerCommand::ALL
        .into_iter()
        .map(|command| {
            let (ok, detail) = match (before.get(command), after.get(command)) {
                (_, Outcome::Pass) => (Some(true), String::new()),
                (Outcome::Fail(_), Outcome::Fail(_)) => (None, ALREADY_FAILING.to_string()),
                (_, Outcome::Fail(problem)) => {
                    // The file as the user knows it, not the parse's key.
                    let file = staged.source_path(&problem.file).map_or_else(
                        || problem.file.clone(),
                        |path| PathBuf::from(shown_path(root, &path)),
                    );
                    let shown = Problem {
                        file,
                        ..problem.clone()
                    };
                    (Some(false), super::tools::clip(&shown.to_string(), 1_500).0)
                }
                (_, Outcome::Unchecked(why)) => (None, format!("not run: {why}")),
            };
            hledger_check(command, ok, detail)
        })
        .collect()
}

/// What check 4 says of a command that failed before the change too.
const ALREADY_FAILING: &str = "already failing before this change";

/// Check 4's entry for one `hledger check` command.
fn hledger_check(command: HledgerCommand, ok: Option<bool>, detail: String) -> Check {
    Check {
        name: format!("hledger {}", command.args().join(" ")),
        ok,
        detail,
        declared: false,
        note: false,
    }
}

/// `path` as the user knows it: relative to the books' folder `root` when
/// it is inside it.
fn shown_path(root: Option<&VaultPath>, path: &VaultPath) -> String {
    root.and_then(|root| path.as_str().strip_prefix(root.as_str()))
        .map_or_else(
            || path.as_str().to_string(),
            |rest| rest.trim_start_matches('/').to_string(),
        )
}

/// A dataset's rows keyed by their first cell, for comparing old and new.
fn keyed(columns: &[datasets::Column], rows: &[Vec<Cell>]) -> HashMap<(String, String), Cell> {
    rows.iter()
        .flat_map(|row| {
            let key = match row.first() {
                Some(Cell::Text(text)) => text.clone(),
                _ => String::new(),
            };
            columns
                .iter()
                .zip(row)
                .skip(1)
                .map(move |(column, cell)| ((key.clone(), column.name.clone()), cell.clone()))
        })
        .collect()
}

fn same(a: Option<&Cell>, b: Option<&Cell>) -> bool {
    let zero = |cell: Option<&Cell>| match cell {
        None | Some(Cell::Empty) => true,
        Some(Cell::Amount(mixed)) => mixed.nonzero().0.is_empty(),
        _ => false,
    };
    match (a, b) {
        (Some(Cell::Amount(x)), Some(Cell::Amount(y))) => {
            let (mut x, mut y) = (x.nonzero().0, y.nonzero().0);
            let normal = |pairs: &mut Vec<(String, ledgeline_core::Dec)>| {
                for (_, q) in pairs.iter_mut() {
                    *q = q.normalized();
                }
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
            };
            normal(&mut x);
            normal(&mut y);
            x == y
        }
        _ => (zero(a) && zero(b)) || a == b,
    }
}

/// Built-in or declared: compare one hledger JSON report on both trees.
fn compare_report(
    trees: &Trees,
    command: &str,
    args: Vec<String>,
    styles: &Styles,
) -> Result<Vec<String>, String> {
    let mut argv = vec![command.to_string()];
    argv.extend(args);
    argv.push("-O".to_string());
    argv.push("json".to_string());
    let (before, after) = trees.run(&argv)?;
    if !before.success() || !after.success() {
        return Err(trees.tidy(&format!(
            "{}{}",
            before.stderr_lossy(),
            after.stderr_lossy()
        )));
    }
    let parse = |output: &ledgeline_core::hledger::Output| {
        serde_json::from_str::<Json>(&output.stdout_lossy())
            .ok()
            .and_then(|json| datasets::from_hledger_json(command, &json))
            .ok_or_else(|| "hledger's answer could not be read".to_string())
    };
    Ok(table_differences(
        command,
        parse(&before)?,
        parse(&after)?,
        styles,
    ))
}

/// [`compare_report`] with core's report engine in hledger's place, where
/// there is no hledger: the same command and words over both journals as
/// their files spell them.
fn compare_native(
    base: &Journal,
    staged: &Journal,
    command: &str,
    args: Vec<String>,
    styles: &Styles,
) -> Result<Vec<String>, String> {
    let mut argv = vec![command.to_string()];
    argv.extend(args);
    let options = super::tools::books::report_options(&argv, &super::tools::books::today())
        .map_err(|e| e.to_string())?;
    let table = |journal: &Journal| {
        let answer =
            ledgeline_core::commands::run(&[journal], &options).map_err(|e| e.to_string())?;
        datasets::from_answer(&answer)
            .ok_or_else(|| format!("core's {command} answer has no table"))
    };
    Ok(table_differences(
        command,
        table(base)?,
        table(staged)?,
        styles,
    ))
}

/// Where two answers to one report differ: `register`'s rows gone or new,
/// otherwise each cell that changed, as `row column: before → after`.
fn table_differences(
    command: &str,
    (old_cols, old_rows): (Vec<datasets::Column>, Vec<Vec<Cell>>),
    (new_cols, new_rows): (Vec<datasets::Column>, Vec<Vec<Cell>>),
    styles: &Styles,
) -> Vec<String> {
    if command == "register" {
        let rows = |rows: &[Vec<Cell>]| -> HashMap<String, i64> {
            rows.iter().fold(HashMap::new(), |mut counts, row| {
                let key = row
                    .iter()
                    .take(4)
                    .map(|cell| styles.cell(cell))
                    .collect::<Vec<_>>()
                    .join(" | ");
                *counts.entry(key).or_insert(0) += 1;
                counts
            })
        };
        let (old, new) = (rows(&old_rows), rows(&new_rows));
        let mut differences: Vec<String> = old
            .iter()
            .filter(|(key, count)| new.get(*key) != Some(count))
            .map(|(key, _)| format!("gone or changed: {key}"))
            .chain(
                new.iter()
                    .filter(|(key, count)| old.get(*key) != Some(count))
                    .map(|(key, _)| format!("new: {key}")),
            )
            .collect();
        differences.sort();
        return differences;
    }
    let (old, new) = (keyed(&old_cols, &old_rows), keyed(&new_cols, &new_rows));
    let mut keys: Vec<&(String, String)> = old.keys().chain(new.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|key| !same(old.get(*key), new.get(*key)))
        .map(|(row, column)| {
            let show = |cell: Option<&Cell>| {
                cell.map_or_else(|| "0".to_string(), |cell| styles.cell(cell))
            };
            format!(
                "{row} {column}: {} → {}",
                show(old.get(&(row.clone(), column.clone()))),
                show(new.get(&(row.clone(), column.clone())))
            )
        })
        .collect()
}

fn touched_accounts(base: &Journal, staged: &Journal, styles: &Styles) -> Vec<String> {
    let postings = |journal: &Journal| -> HashMap<String, HashMap<String, i64>> {
        let mut out: HashMap<String, HashMap<String, i64>> = HashMap::new();
        for t in &journal.transactions {
            for p in &t.postings {
                let amount: Vec<String> = p
                    .amounts
                    .iter()
                    .map(|a| styles.amount(&a.commodity.0, a.quantity))
                    .collect();
                let key = format!("{} {} {}", t.date, t.description, amount.join(","));
                *out.entry(p.account.0.clone())
                    .or_default()
                    .entry(key)
                    .or_insert(0) += 1;
            }
        }
        out
    };
    let (old, new) = (postings(base), postings(staged));
    let mut touched: Vec<String> = old
        .keys()
        .chain(new.keys())
        .filter(|account| old.get(*account) != new.get(*account))
        .cloned()
        .collect();
    touched.sort();
    touched.dedup();
    touched
}

fn covered(account: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim();
        match pattern.strip_suffix('*') {
            Some(prefix) => account.starts_with(prefix),
            None => account == pattern || account.starts_with(&format!("{pattern}:")),
        }
    })
}

/// How a `balance_unchanged` promise values balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Valuing {
    AsWritten,
    Cost,
    Market,
}

impl Valuing {
    /// The promise's `valuation`: none, `cost` or `market`.
    fn of(valuation: Option<&str>) -> Result<Self, String> {
        match valuation.map(str::trim) {
            None | Some("" | "none") => Ok(Self::AsWritten),
            Some("cost") => Ok(Self::Cost),
            Some("market") => Ok(Self::Market),
            Some(other) => Err(format!("valuation \"{other}\" is not cost/market/none")),
        }
    }
}

/// The `balance` words a `balance_unchanged` promise is checked with:
/// the query's `terms`, historical balances (each month end's, when
/// `monthly`), rolled up to `depth`, over both journals' dates, valued.
fn balance_args(
    mut terms: Vec<String>,
    monthly: bool,
    depth: Option<u32>,
    valuing: Valuing,
    base: &Journal,
    staged: &Journal,
) -> Vec<String> {
    terms.push("-H".to_string());
    if let Some(depth) = depth {
        terms.push(format!("--depth={}", depth.clamp(1, 20)));
    }
    if monthly {
        terms.push("-M".to_string());
    }
    terms.extend(span(base, staged));
    match valuing {
        Valuing::AsWritten => {}
        Valuing::Cost => terms.push("-B".to_string()),
        Valuing::Market => terms.push("-V".to_string()),
    }
    terms
}

/// `-b FIRST -e LAST+1` covering every dated item of both journals, so a
/// report over the old and the new books has the same periods even when the
/// change moves the first or last date.
fn span(base: &Journal, staged: &Journal) -> Vec<String> {
    let dates = |journal: &Journal| -> Vec<String> {
        journal
            .transactions
            .iter()
            .map(|t| t.date.clone())
            .chain(journal.prices.iter().map(|p| p.date().to_string()))
            .collect()
    };
    let all: Vec<String> = dates(base).into_iter().chain(dates(staged)).collect();
    let (Some(first), Some(last)) = (all.iter().min(), all.iter().max()) else {
        return Vec::new();
    };
    let after = chrono::NaiveDate::parse_from_str(last, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.succ_opt())
        .map_or_else(|| last.clone(), |d| d.format("%Y-%m-%d").to_string());
    vec!["-b".to_string(), first.clone(), "-e".to_string(), after]
}

fn invariant_check(
    invariant: &InvariantInput,
    trees: Option<&Trees>,
    base: &JournalEditor,
    staged: &JournalEditor,
    styles: &Styles,
) -> Check {
    let name = invariant.describe();
    let result: Result<Vec<String>, String> = match invariant {
        InvariantInput::TransactionCount { delta } => {
            let change = staged.journal().transactions.len() as i64
                - base.journal().transactions.len() as i64;
            Ok(if change == *delta {
                vec![]
            } else {
                vec![format!("it changes by {change:+}")]
            })
        }
        InvariantInput::OnlyAccountsTouched { accounts } => {
            Ok(touched_accounts(base.journal(), staged.journal(), styles)
                .into_iter()
                .filter(|account| !covered(account, accounts))
                .map(|account| format!("{account} changes"))
                .collect())
        }
        InvariantInput::BalanceUnchanged {
            query,
            monthly,
            valuation,
            depth,
        } => query_terms(query)
            .map_err(|e| e.0)
            .and_then(|terms| Ok((terms, Valuing::of(valuation.as_deref())?)))
            .and_then(|(terms, valuing)| {
                let args = || {
                    balance_args(
                        terms.clone(),
                        *monthly,
                        *depth,
                        valuing,
                        base.journal(),
                        staged.journal(),
                    )
                };
                match (trees, valuing) {
                    (Some(trees), _) => compare_report(trees, "balance", args(), styles),
                    // No hledger here (the iOS app): the same promise,
                    // checked natively. Both sides as hledger reads them (lot
                    // tracking, inferred conversion costs), so a balance at
                    // cost is hledger's `-B`.
                    (None, Valuing::AsWritten | Valuing::Cost) => native::balance_differences(
                        &ledgeline_core::pipeline::processed(base.journal(), false),
                        &ledgeline_core::pipeline::processed(staged.journal(), false),
                        &terms,
                        *monthly,
                        valuing == Valuing::Cost,
                        *depth,
                        styles,
                    ),
                    // At market value: core's own `balance`, asked what
                    // hledger would be.
                    (None, Valuing::Market) => {
                        compare_native(base.journal(), staged.journal(), "balance", args(), styles)
                    }
                }
            }),
        InvariantInput::RegisterUnchanged { query } => match trees {
            None => query_terms(query).map_err(|e| e.0).and_then(|terms| {
                native::register_differences(base.journal(), staged.journal(), &terms, styles)
            }),
            Some(trees) => query_terms(query).map_err(|e| e.0).and_then(|mut args| {
                args.extend(span(base.journal(), staged.journal()));
                compare_report(trees, "register", args, styles)
            }),
        },
    };
    let (ok, detail) = match result {
        Ok(differences) if differences.is_empty() => (Some(true), String::new()),
        Ok(differences) => {
            let more = differences.len().saturating_sub(12);
            let mut detail = differences
                .into_iter()
                .take(12)
                .collect::<Vec<_>>()
                .join("\n");
            if more > 0 {
                detail.push_str(&format!("\n…and {more} more"));
            }
            (Some(false), detail)
        }
        // A promise Ledgeline can't check is not a kept promise.
        Err(error) => (Some(false), format!("couldn't check: {error}")),
    };
    Check {
        name,
        ok,
        detail,
        declared: true,
        note: false,
    }
}

/// Stage `input` (only `selection` of its edits, or all) and check it.
/// Blocking: clones the editor, may run hledger several times.
pub(crate) fn stage(
    state: &Host,
    input: &ProposalInput,
    selection: Option<&[usize]>,
) -> Result<Staged, StageError> {
    if input.edits.is_empty() || input.edits.len() > MAX_EDITS {
        return Err(StageError::Edits(format!(
            "a proposal has 1 to {MAX_EDITS} edits"
        )));
    }
    let selection: Vec<usize> = match selection {
        Some(picked) => {
            let mut picked = picked.to_vec();
            picked.sort_unstable();
            picked.dedup();
            if picked.is_empty() || picked.iter().any(|&i| i >= input.edits.len()) {
                return Err(StageError::Edits(
                    "pick at least one of the proposal's edits".to_string(),
                ));
            }
            picked
        }
        None => (0..input.edits.len()).collect(),
    };
    let edits: Vec<&EditInput> = selection.iter().map(|&i| &input.edits[i]).collect();
    let mut base = current_editor(state)?;
    let mut staged = base.clone();
    let plan = apply_and_sort(&mut staged, &edits, state.auto_sort_journal())
        .map_err(StageError::Edits)?;

    let location = state.snapshot().storage();
    let root = location.as_ref().map(|l| l.root_dir());
    // The text each changed file has now. Never a default: undo writes it
    // back, so a file the base editor hadn't buffered (one holding only
    // declarations) is read, as the staged editor read it.
    let changed: Vec<(VaultPath, String, String)> = staged
        .dirty_sources()
        .into_iter()
        .map(|path| {
            let before = base.source_text(&path).map_err(|error| {
                StageError::Unavailable(format!("{path} could not be read: {error}"))
            })?;
            let after = staged
                .file_text(&path)
                .ok_or_else(|| StageError::Unavailable(format!("{path} has no staged text")))?;
            Ok((path, before, after))
        })
        .collect::<Result<_, StageError>>()?;
    let files: Vec<FileChange> = changed
        .into_iter()
        .map(|(path, before, after)| {
            let id = shown_path(root.as_ref(), &path);
            let diff = similar::TextDiff::from_lines(&before, &after)
                .unified_diff()
                .context_radius(3)
                .header(&id, &id)
                .to_string();
            FileChange {
                id,
                path,
                before,
                after,
                diff: state.redact(&diff),
            }
        })
        .collect();

    let styles = Styles::of(base.journal());
    let mut checks = vec![
        Check {
            name: "The journal parses and every transaction balances".to_string(),
            ok: Some(true),
            detail: String::new(),
            declared: false,
            note: false,
        },
        untouched_check(&base, &staged, &plan),
    ];
    let trees = Trees::new(state, &base, &staged);
    match &trees {
        Ok(trees) => checks.extend(hledger_checks(trees)),
        Err(_) => checks.extend(native_hledger_checks(&base, &staged, root.as_ref())),
    }
    checks.extend(
        input.invariants.iter().take(12).map(|invariant| {
            invariant_check(invariant, trees.as_ref().ok(), &base, &staged, &styles)
        }),
    );
    if !plan.warnings.is_empty() {
        checks.push(Check {
            name: "Renames that keep a declaration".to_string(),
            ok: None,
            detail: plan
                .warnings
                .iter()
                .map(|(edit, warning)| format!("edit {}: {warning}", edit + 1))
                .collect::<Vec<_>>()
                .join(" "),
            declared: false,
            note: true,
        });
    }
    let unused = left_unused(base.journal(), staged.journal());
    if !unused.is_empty() {
        checks.push(Check {
            name: "Accounts left declared but unused".to_string(),
            ok: None,
            detail: format!(
                "Nothing posts to {} after this change, but the books still declare {}. Add a \
                 remove_account edit for each unless the user wants to keep {}.",
                unused.join(", "),
                if unused.len() == 1 { "it" } else { "them" },
                if unused.len() == 1 { "it" } else { "them" },
            ),
            declared: false,
            note: true,
        });
    }
    Ok(Staged {
        files,
        checks,
        base: base_token(&base),
        selection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every include a proposal adds or removes is named, per file; a moved
    /// line is no change, and a comment mentioning include is not one.
    #[test]
    fn include_changes_name_every_added_and_removed_include() {
        let file = |id: &str, before: &str, after: &str| FileChange {
            id: id.to_string(),
            path: VaultPath::root(),
            before: before.to_string(),
            after: after.to_string(),
            diff: String::new(),
        };
        let changes = include_changes(&[
            file(
                "main.journal",
                "include a.journal\ninclude b.journal\n",
                "include b.journal\n; include not.journal\ninclude ../x.journal\n",
            ),
            file(
                "2026.journal",
                "include q1.journal\nx\n",
                "x\ninclude q1.journal\n",
            ),
        ]);
        let seen: Vec<(&str, &str, &str)> = changes
            .iter()
            .map(|c| (c.file.as_str(), c.change, c.line.as_str()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("main.journal", "added", "include ../x.journal"),
                ("main.journal", "removed", "include a.journal"),
            ]
        );
    }

    #[test]
    fn an_include_outside_the_scratch_copy_is_found() {
        assert_eq!(include_outside("include accounts.journal\n"), None);
        assert_eq!(include_outside("include sub/*.journal\n"), None);
        assert_eq!(include_outside("; include /etc/x\n"), None);
        assert_eq!(include_outside("includes /x\n"), None);
        assert_eq!(
            include_outside("2026-01-01 x\ninclude /books/prices.journal\n"),
            Some("/books/prices.journal")
        );
        assert_eq!(
            include_outside("include ~/prices.journal"),
            Some("~/prices.journal")
        );
        assert_eq!(
            include_outside("!include\ttimedot:/t/time.timedot"),
            Some("timedot:/t/time.timedot")
        );
    }

    const BOOKS: &str = "commodity $1,000.00\n\n2026-03-14 Apple\n    liabilities:card  -$30.21\n    expenses:apple\n";

    /// Without hledger, a promise at market value is checked with core's
    /// `balance -H -V`: shares bought at another price keep their value at
    /// the month-end price but not their cost; more shares change both.
    #[test]
    fn a_market_value_promise_is_checked_without_hledger() {
        let before = "commodity $1,000.00\n\nP 2026-03-31 ACME $60.00\n\n\
                      2026-03-01 shares\n    assets:broker  2 ACME @ $50.00\n    assets:bank\n";
        let base = JournalEditor::from_text("/tmp/x.journal", before).expect("editor");
        let styles = Styles::of(base.journal());
        let check = |after: &str, valuation: &str| {
            let staged = JournalEditor::from_text("/tmp/x.journal", after).expect("editor");
            let promise = InvariantInput::BalanceUnchanged {
                query: vec!["assets:broker".to_string()],
                monthly: false,
                valuation: Some(valuation.to_string()),
                depth: None,
            };
            invariant_check(&promise, None, &base, &staged, &styles)
        };
        let repriced = before.replace("2 ACME @ $50.00", "2 ACME @ $55.00");
        let kept = check(&repriced, "market");
        assert_eq!(kept.ok, Some(true), "{}", kept.detail);
        assert_eq!(check(&repriced, "cost").ok, Some(false));
        let more = check(&before.replace("2 ACME", "3 ACME"), "market");
        assert_eq!(more.ok, Some(false));
        assert!(more.detail.contains("assets:broker"), "{}", more.detail);
        assert!(more.detail.contains("$120 → $180"), "{}", more.detail);
    }

    fn books() -> Journal {
        parse_journal(BOOKS, "test").expect("parses")
    }

    fn ctx() -> Ctx {
        Ctx::of(&books(), "")
    }

    fn posting(account: &str, amount: Option<&str>) -> PostingInput {
        PostingInput {
            account: account.into(),
            amount: amount.map(str::to_string),
            comment: None,
        }
    }

    #[test]
    fn amounts_parse_strictly_in_the_books_style() {
        let ok = parse_transaction(
            &ctx(),
            "2026-03-15",
            "Split",
            None,
            &[
                posting("expenses:a", Some("$2.99")),
                posting("assets:b", None),
            ],
        )
        .expect("parses");
        assert_eq!(
            ok.postings[0].amounts[0].quantity,
            ledgeline_core::Dec::new(299, 2)
        );
        for bad in [">$2.99", "，14.99", "$2.99 ; x", "$1 = $5", "2.99 EUR"] {
            let result = parse_transaction(
                &ctx(),
                "2026-03-15",
                "x",
                None,
                &[posting("expenses:a", Some(bad)), posting("assets:b", None)],
            );
            assert!(result.is_err(), "{bad} was accepted");
        }
        assert!(
            parse_transaction(
                &ctx(),
                "Mar 14, 2026",
                "x",
                None,
                &[posting("a", Some("$1"))]
            )
            .is_err()
        );
        assert!(
            parse_transaction(
                &ctx(),
                "2026-03-15",
                "two\nlines",
                None,
                &[posting("a", Some("$1"))]
            )
            .is_err()
        );
        assert!(
            parse_transaction(
                &ctx(),
                "2026-03-15",
                "x",
                None,
                &[posting("a  b", Some("$1"))]
            )
            .is_err()
        );
    }

    fn one(
        ctx: &Ctx,
        amount: &str,
        account: &str,
        comment: Option<&str>,
    ) -> Result<Transaction, String> {
        parse_transaction(
            ctx,
            "2026-03-15",
            "x",
            None,
            &[
                PostingInput {
                    account: account.into(),
                    amount: Some(amount.into()),
                    comment: comment.map(str::to_string),
                },
                posting("assets:b", None),
            ],
        )
    }

    #[test]
    fn an_amount_the_books_mark_would_misread_is_refused() {
        // `$2,99` in books that write `$1,000.00` would be $299.00.
        let error = one(&ctx(), "$2,99", "expenses:a", None).expect_err("refused");
        assert!(error.contains("ambiguous"), "{error}");
        for bad in ["$1,5", "$12,34,567.00", "$1.234,50"] {
            assert!(one(&ctx(), bad, "expenses:a", None).is_err(), "{bad}");
        }
        let ok = one(&ctx(), "$1,234.50", "expenses:a", None).expect("thousands parse");
        assert_eq!(
            ok.postings[0].amounts[0].quantity,
            ledgeline_core::Dec::new(123_450, 2)
        );
        // Decimal-comma books: `1.234,50 €` reads, `0.99 €` doesn't.
        let euro = parse_journal(
            "commodity 1.000,00 €\n\n2026-03-14 x\n    a  1,00 €\n    b\n",
            "test",
        )
        .expect("parses");
        let euro = Ctx::of(&euro, "");
        let ok = one(&euro, "1.234,50 €", "expenses:a", None).expect("parses");
        assert_eq!(
            ok.postings[0].amounts[0].quantity,
            ledgeline_core::Dec::new(123_450, 2)
        );
        assert!(one(&euro, "0.99 €", "expenses:a", None).is_err());
        // A cost and a lot date are numbers too, and read fine.
        assert!(
            number_literals("10 AAPL @ $1,234.50") == ["10", "1,234.50"],
            "{:?}",
            number_literals("10 AAPL @ $1,234.50")
        );
        assert_eq!(
            number_literals("{$10, 2026-01-01}"),
            ["10", "2026", "01", "01"]
        );
    }

    #[test]
    fn virtual_postings_and_date_tags_are_not_proposed() {
        for account in ["(assets:cash)", "[assets:cash]"] {
            let error = one(&ctx(), "$1", account, None).expect_err("refused");
            assert!(error.contains("virtual"), "{error}");
        }
        for comment in [
            "date:2026-04-01",
            "paid, date2:2026-04-01",
            "[2026-04-01]",
            "[=2026-04-01]",
        ] {
            let error = one(&ctx(), "$1", "expenses:a", Some(comment)).expect_err(comment);
            assert!(error.contains("date"), "{error}");
        }
        assert!(one(&ctx(), "$1", "expenses:a", Some("updated: yes, see [note]")).is_ok());
        let tag = edit_op(
            &ctx(),
            &books().transactions[0],
            &OpInput::SetTag {
                name: "date2".into(),
                value: Some("2026-04-01".into()),
            },
        );
        assert!(tag.is_err());
    }

    #[test]
    fn edits_must_name_the_transaction_they_mean() {
        let journal = books();
        assert!(target(&journal, 1, "2026-03-14", "Apple").is_ok());
        let wrong = target(&journal, 1, "2026-03-14", "Amazon").expect_err("mismatch");
        assert!(wrong.contains("with transactions"), "{wrong}");
        assert!(target(&journal, 9, "2026-03-14", "Apple").is_err());
    }

    #[test]
    fn account_patterns() {
        let patterns = vec![
            "assets:home".to_string(),
            "equity:*unreal".to_string(),
            "income:x*".to_string(),
        ];
        assert!(covered("assets:home", &patterns));
        assert!(covered("assets:home:cost", &patterns));
        assert!(!covered("assets:homestead", &patterns));
        assert!(covered("income:xyz", &patterns));
        assert!(
            !covered("equity:unrealized", &patterns),
            "no infix wildcard"
        );
    }

    #[test]
    fn proposals_deserialize_strictly() {
        let json = serde_json::json!({
            "title": "Split the Apple charge",
            "rationale": "Invoice lines",
            "edits": [{"kind": "edit_transaction", "index": 1, "date": "2026-03-14", "description": "Apple",
                       "ops": [{"op": "replace_postings", "postings": [1], "with": [
                           {"account": "expenses:icloud", "amount": "$2.99"},
                           {"account": "expenses:software", "amount": "$9.99"},
                           {"account": "expenses:movies", "amount": "$14.99"},
                           {"account": "expenses:tax", "amount": "$2.24"}]}]}],
            "invariants": [{"kind": "transaction_count", "delta": 0}, {"kind": "balance_unchanged", "query": ["liabilities"]}]
        });
        let input: ProposalInput = serde_json::from_value(json).expect("valid");
        assert_eq!(input.edits.len(), 1);
        let bad = serde_json::json!({"title": "x", "rationale": "y", "edits": [{"kind": "write_file", "path": "/etc/x"}]});
        assert!(serde_json::from_value::<ProposalInput>(bad).is_err());
    }

    #[test]
    fn a_split_applies_in_memory() {
        let mut editor = JournalEditor::from_text("/tmp/x.journal", BOOKS).expect("editor");
        let edit = EditInput::EditTransaction {
            index: 1,
            date: "2026-03-14".into(),
            description: "Apple".into(),
            ops: vec![OpInput::ReplacePostings {
                postings: vec![1],
                with: vec![
                    posting("expenses:icloud", Some("$2.99")),
                    posting("expenses:movies", Some("$27.22")),
                ],
            }],
        };
        apply_edits(&mut editor, &[&edit]).expect("applies");
        let text = editor.text();
        assert!(
            text.contains("expenses:icloud") && text.contains("$27.22"),
            "{text}"
        );
        assert!(!text.contains("expenses:apple"));
        // Unbalanced replacement is refused by the editor.
        let mut editor = JournalEditor::from_text("/tmp/x.journal", BOOKS).expect("editor");
        let bad = EditInput::EditTransaction {
            index: 1,
            date: "2026-03-14".into(),
            description: "Apple".into(),
            ops: vec![OpInput::ReplacePostings {
                postings: vec![1],
                with: vec![posting("expenses:icloud", Some("$2.99"))],
            }],
        };
        assert!(apply_edits(&mut editor, &[&bad]).is_err());
    }

    /// Two transactions, in order, and an edit moving the first one's date
    /// past the second's.
    fn redated() -> (JournalEditor, EditInput) {
        let text = "2026-03-01 First\n    expenses:a  $1.00\n    assets:bank\n\n\
                    2026-03-10 Second\n    expenses:b  $2.00\n    assets:bank\n";
        let editor = JournalEditor::from_text("/tmp/x.journal", text).expect("editor");
        let edit = EditInput::EditTransaction {
            index: 1,
            date: "2026-03-01".into(),
            description: "First".into(),
            ops: vec![OpInput::SetDate {
                value: "2026-03-20".into(),
            }],
        };
        (editor, edit)
    }

    fn descriptions(editor: &JournalEditor) -> Vec<String> {
        editor
            .journal()
            .transactions
            .iter()
            .map(|t| t.description.clone())
            .collect()
    }

    #[test]
    fn with_keep_sorted_a_redated_transaction_moves_into_date_order() {
        let (mut editor, edit) = redated();
        apply_and_sort(&mut editor, &[&edit], true).expect("applies");
        assert_eq!(descriptions(&editor), ["Second", "First"]);
        assert!(
            editor.text().starts_with("2026-03-10 Second\n"),
            "{}",
            editor.text()
        );
    }

    #[test]
    fn without_keep_sorted_a_redated_transaction_stays_where_it_was() {
        let (mut editor, edit) = redated();
        apply_and_sort(&mut editor, &[&edit], false).expect("applies");
        assert_eq!(descriptions(&editor), ["First", "Second"]);
    }

    /// An opening balance with many postings and an inferred equity leg, as
    /// in the case that failed for a real user (invented numbers).
    fn opening_books() -> String {
        let mut text = String::from(
            "commodity $1,000.00\n\n2025-01-01 Opening Balance\n    assets:home:cost  $194,028.97\n",
        );
        for n in 1..=21 {
            text.push_str(&format!("    assets:bank:account{n}  ${n}00.00\n"));
        }
        text.push_str("    equity:opening\n\n2025-01-01 revalue home to market estimate\n    assets:home:unrealized  $5,971.03\n    equity:unrealized\n");
        text
    }

    #[test]
    fn a_posting_replaced_in_another_commodity_applies_and_the_equity_leg_is_inferred() {
        // Proposal (b) from the user's session, shape for shape: it was
        // refused as "did not round-trip" because the inferred equity leg's
        // amount changed, which is what replacing a posting does.
        let input: ProposalInput = read_input(serde_json::json!({
            "edits": [
                {"format": "1.00 HOUSE", "kind": "declare_commodity"},
                {"date": "2025-01-01", "description": "Opening Balance", "index": 1, "kind": "edit_transaction",
                 "ops": [{"op": "replace_postings", "postings": [0],
                          "with": [{"account": "assets:home:cost", "amount": "194028.97 HOUSE"}]}]},
                {"commodity": "HOUSE", "kind": "add_prices", "prices": [{"date": "2025-01-01", "price": "$1.00"}]},
                {"date": "2025-01-01", "description": "revalue home to market estimate", "index": 2, "kind": "delete_transaction"}
            ],
            "invariants": [{"kind": "balance_unchanged", "query": ["assets:home:cost"], "valuation": "cost"}],
            "rationale": "r", "title": "Convert home to priced commodity"
        }))
        .expect("reads");
        let mut editor =
            JournalEditor::from_text("/tmp/x.journal", &opening_books()).expect("editor");
        let edits: Vec<&EditInput> = input.edits.iter().collect();
        apply_edits(&mut editor, &edits).expect("applies");
        let text = editor.text();
        assert!(
            text.contains("    assets:home:cost  194028.97 HOUSE\n"),
            "{text}"
        );
        assert!(
            text.contains("    equity:opening\n"),
            "still inferred: {text}"
        );
        assert!(!text.contains("revalue"), "{text}");
    }

    #[test]
    fn an_edit_that_fails_to_apply_is_named_with_its_number_and_target() {
        let mut editor = JournalEditor::from_text("/tmp/x.journal", BOOKS).expect("editor");
        let edits = [
            EditInput::DeclareAccount {
                account: "expenses:icloud".into(),
                account_type: None,
            },
            EditInput::EditTransaction {
                index: 1,
                date: "2026-03-14".into(),
                description: "Apple".into(),
                ops: vec![OpInput::ReplacePostings {
                    postings: vec![1],
                    with: vec![posting("expenses:icloud", Some("$2.99"))],
                }],
            },
        ];
        let edits: Vec<&EditInput> = edits.iter().collect();
        let error = apply_edits(&mut editor, &edits).expect_err("unbalanced");
        assert_eq!(
            error,
            "edit 2 of 2 (edit_transaction #1 2026-03-14 \"Apple\"): the transaction does not \
             balance (the one dated 2026-03-14): its postings sum to $-27.22 instead of zero. \
             The other edits had no problems up to this one; change only this one."
        );
    }

    #[test]
    fn every_edit_that_does_not_expand_is_reported() {
        let edits = [
            EditInput::DeclareCommodity {
                format: "1 HOUSE".into(),
            },
            EditInput::DeleteTransaction {
                index: 9,
                date: "2026-03-14".into(),
                description: "Apple".into(),
            },
            EditInput::AddTransaction {
                date: "2026-03-15".into(),
                description: "x".into(),
                postings: vec![posting("a", Some("100")), posting("b", None)],
                comment: None,
            },
        ];
        let edits: Vec<&EditInput> = edits.iter().collect();
        let error = expand(&books(), &edits).expect_err("three problems");
        let lines: Vec<&str> = error.lines().collect();
        assert_eq!(lines.len(), 3, "{error}");
        assert!(
            lines[0].starts_with("- edit 1 of 3: \"1 HOUSE\" needs a decimal mark"),
            "{error}"
        );
        assert!(
            lines[1].starts_with("- edit 2 of 3: there is no transaction #9"),
            "{error}"
        );
        assert_eq!(
            lines[2],
            "- edit 3 of 3: the amount 100 has no commodity; write it with one, e.g. \"$100\""
        );
    }

    #[test]
    fn a_price_needs_a_currency_the_books_have() {
        // From a real eval run (gemma, propose-home-commodity): "410000"
        // was written `P … HOUSE 410000`, and only hledger's commodity check
        // caught it, as a failed check the model couldn't place.
        let prices = |prices: &[(&str, &str)]| EditInput::AddPrices {
            commodity: "HOUSE".into(),
            prices: prices
                .iter()
                .map(|(date, price)| PriceInput {
                    date: (*date).into(),
                    price: (*price).into(),
                })
                .collect(),
        };
        let declare = EditInput::DeclareCommodity {
            format: "1.00 HOUSE".into(),
        };
        let bad = prices(&[
            ("2026-01-01", "410000"),
            ("2026-02-01", "2 HOUSE"),
            ("2026-03-01", "7 EUR"),
            ("2026-04-01", "$1.00"),
        ]);
        let error = expand(&books(), &[&declare, &bad]).expect_err("three bad prices");
        assert_eq!(
            error,
            "- edit 2 of 2: the price 410000 for HOUSE on 2026-01-01 has no currency; write it \
             with one, e.g. \"$410000\"; the price 2 HOUSE on 2026-02-01 prices HOUSE in itself; \
             give its value in a currency ($); the price 7 EUR on 2026-03-01 is in \"EUR\", which \
             the books don't have (they use $)"
        );
        let good = prices(&[("2026-01-01", "$410,000.00")]);
        expand(&books(), &[&declare, &good]).expect("a priced house");
        // Books with no currency at all may price in bare numbers.
        let bare = parse_journal("2026-01-01 x\n    a  5\n    b\n", "t").expect("parses");
        expand(&bare, &[&declare, &prices(&[("2026-01-01", "410000")])])
            .expect("nothing to name it in");
    }

    /// Books with their declarations in a file of their own, as many keep them.
    fn split_books() -> (JournalEditor, VaultPath) {
        let vault = std::sync::Arc::new(
            ledgeline_core::vault::MemVault::with_root("/books")
                .with_file(
                    "main.journal",
                    "include accounts.journal\n\n2026-01-01 Bought the house\n    assets:home:cost  $400,000.00\n    assets:bank\n\n2026-06-30 Revalue\n    assets:home:unrealized  $20,000.00\n    equity:unrealized:home\n\n2026-07-01 Coffee\n    expenses:coffee  $4.00\n    assets:bank\n",
                )
                .with_file(
                    "accounts.journal",
                    "commodity $1,000.00\n; the house, at cost plus revaluations\naccount assets:home:cost  ; type: A\naccount assets:home:unrealized  ; type: A\n    ; revaluations\naccount equity:unrealized:home  ; type: E\naccount assets:bank  ; type: A\naccount expenses:coffee  ; type: X\n",
                ),
        );
        let editor = JournalEditor::open_in(vault, VaultPath::new("main.journal").expect("path"))
            .expect("opens");
        (editor, VaultPath::new("accounts.journal").expect("path"))
    }

    fn accounts_text(editor: &JournalEditor, accounts: &VaultPath) -> String {
        editor.file_text(accounts).expect("buffered")
    }

    fn tag(account: &str, name: &str, value: Option<&str>) -> EditInput {
        EditInput::SetAccountTag {
            account: account.into(),
            name: name.into(),
            value: value.map(Into::into),
        }
    }

    #[test]
    fn set_account_tag_edits_the_directive_where_it_is() {
        let (mut editor, accounts) = split_books();
        let unit = tag("assets:home:unrealized", "note", Some("yearly"));
        let kind = tag("expenses:coffee", "type", Some("C"));
        apply_edits(&mut editor, &[&unit, &kind]).expect("applies");
        let text = accounts_text(&editor, &accounts);
        assert!(
            text.contains(
                "account assets:home:unrealized  ; type: A, note:yearly\n    ; revaluations\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("account expenses:coffee  ; type: C\n"),
            "{text}"
        );
        assert!(
            !editor.text().contains("account expenses:coffee"),
            "nothing appended"
        );
    }

    #[test]
    fn two_tags_on_one_declared_account_are_one_line_edit() {
        let (mut editor, accounts) = split_books();
        let track = tag("expenses:coffee", "track", Some("sum"));
        let better = tag("expenses:coffee", "better", Some("down"));
        let kind = tag("expenses:coffee", "type", Some("C"));
        let again = tag("expenses:coffee", "track", Some("count"));
        apply_edits(&mut editor, &[&track, &better, &kind, &again]).expect("applies");
        let text = accounts_text(&editor, &accounts);
        assert!(
            text.contains("account expenses:coffee  ; type: C, track:count, better:down\n"),
            "{text}"
        );
    }

    #[test]
    fn set_account_tag_declares_an_undeclared_account_once() {
        let (mut editor, _) = split_books();
        let track = tag("routine:stretch", "track", Some("check"));
        let better = tag("routine:stretch", "better", Some("up"));
        let removed = tag("routine:floss", "track", None);
        apply_edits(&mut editor, &[&track, &better, &removed]).expect("applies");
        let main = editor.text();
        assert_eq!(main.matches("account routine:stretch").count(), 1, "{main}");
        assert!(
            main.contains("account routine:stretch  ; track:check, better:up\n"),
            "{main}"
        );
        assert!(
            !main.contains("routine:floss"),
            "removing from nothing adds nothing"
        );
    }

    #[test]
    fn set_account_tag_refuses_bad_tags_and_a_double_declaration() {
        let (editor, _) = split_books();
        let books = editor.journal().clone();
        for (bad, why) in [
            (tag("expenses:coffee", "a b", Some("x")), "not a tag name"),
            (tag("expenses:coffee", "tags", Some("a, b")), "can't hold"),
        ] {
            let error = expand(&books, &[&bad]).expect_err("refused");
            assert!(error.contains(why), "{error}");
        }
        let declare = EditInput::DeclareAccount {
            account: "x:y".into(),
            account_type: None,
        };
        let error =
            expand(&books, &[&declare, &tag("x:y", "type", Some("X"))]).expect_err("refused");
        assert!(error.contains("set_account_tag declares it"), "{error}");
    }

    #[test]
    fn set_account_tag_is_read_but_not_in_ledgelines_shapes() {
        let input = input::read_input(serde_json::json!({
            "title": "t", "rationale": "r",
            "edits": [{"kind": "set_account_tag", "account": "a", "name": "track", "value": "sum"}]
        }))
        .expect("reads");
        assert_eq!(input.edits, vec![tag("a", "track", Some("sum"))]);
        assert!(
            input::KINDS
                .iter()
                .all(|(name, _)| *name != "set_account_tag")
        );
    }

    #[test]
    fn a_rename_renames_the_declaration_where_it_is() {
        let (mut editor, accounts) = split_books();
        let rename = EditInput::Bulk {
            query: "acct:expenses:coffee".into(),
            op: BulkOp::RenameAccount {
                from: "expenses:coffee".into(),
                to: "expenses:dining:coffee".into(),
            },
        };
        apply_edits(&mut editor, &[&rename]).expect("applies");
        let text = accounts_text(&editor, &accounts);
        assert!(
            text.contains("\naccount expenses:dining:coffee  ; type: X\n"),
            "{text}"
        );
        assert!(!text.contains("account expenses:coffee"), "{text}");
        assert!(
            !editor.text().contains("account expenses:dining"),
            "nothing appended: {}",
            editor.text()
        );
    }

    #[test]
    fn a_merging_rename_carries_the_comment_and_refuses_a_type_clash() {
        let (mut editor, accounts) = split_books();
        let merge = EditInput::Bulk {
            query: "acct:assets:home:unrealized".into(),
            op: BulkOp::RenameAccount {
                from: "assets:home:unrealized".into(),
                to: "assets:home:cost".into(),
            },
        };
        apply_edits(&mut editor, &[&merge]).expect("applies");
        let text = accounts_text(&editor, &accounts);
        assert!(
            text.contains("\naccount assets:home:cost  ; type: A, revaluations\n"),
            "{text}"
        );
        assert!(!text.contains("assets:home:unrealized"), "{text}");

        let (mut editor, _) = split_books();
        let clash = EditInput::Bulk {
            query: "acct:expenses:coffee".into(),
            op: BulkOp::RenameAccount {
                from: "expenses:coffee".into(),
                to: "assets:bank".into(),
            },
        };
        let error = apply_edits(&mut editor, &[&clash]).expect_err("refused");
        assert!(error.contains("type: is X"), "{error}");
    }

    #[test]
    fn a_merging_rename_keeps_a_declaration_with_alias_lines_and_warns() {
        let books = ledgeline_core::parse_journal(
            "account expenses:a\n    ; budget: monthly\n    alias groceries\n\
             account expenses:b\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
            "main.journal",
        )
        .expect("parses");
        let merge = EditInput::Bulk {
            query: "acct:expenses:a".into(),
            op: BulkOp::RenameAccount {
                from: "expenses:a".into(),
                to: "expenses:b".into(),
            },
        };
        let plan = expand(&books, &[&merge]).expect("not refused");
        assert_eq!(
            plan.warnings,
            [(
                0,
                "expenses:a keeps its declaration because it has alias lines under it; remove \
                 it by hand if you no longer need it."
                    .to_string()
            )]
        );
        // The declaration stays; its budget tag still moves onto the target.
        assert!(
            plan.lines.iter().all(|(_, change)| !matches!(
                change,
                LineChange::Declaration(DeclarationChange::Undeclare { .. })
            )),
            "{:?}",
            plan.lines
        );
        assert!(plan.lines.iter().any(|(_, change)| matches!(
            change,
            LineChange::Declaration(DeclarationChange::Enrich { tags, .. })
                if tags == &[("budget".to_string(), "monthly".to_string())]
        )));
    }

    #[test]
    fn a_partial_rename_declares_the_new_name_beside_the_old() {
        let (mut editor, accounts) = split_books();
        let rename = EditInput::Bulk {
            query: "acct:assets:bank date:2026-07".into(),
            op: BulkOp::RenameAccount {
                from: "assets:bank".into(),
                to: "assets:checking".into(),
            },
        };
        apply_edits(&mut editor, &[&rename]).expect("applies");
        assert_eq!(
            editor.file_text(&accounts),
            None,
            "the declarations file is left alone"
        );
        assert!(
            editor
                .text()
                .ends_with("account assets:checking  ; type: A\n"),
            "{}",
            editor.text()
        );
    }

    #[test]
    fn retired_accounts_and_stale_comments_go_in_the_same_proposal() {
        let (mut editor, accounts) = split_books();
        let edits = [
            EditInput::Bulk {
                query: "desc:Revalue".into(),
                op: BulkOp::Delete,
            },
            EditInput::RemoveAccount {
                account: "assets:home:unrealized".into(),
            },
            EditInput::RemoveAccount {
                account: "equity:unrealized:home".into(),
            },
            EditInput::EditLine {
                file: "accounts.journal".into(),
                line: 2,
                old: "; the house, at cost plus revaluations ".into(),
                new: "; the house, at cost".into(),
            },
        ];
        let refs: Vec<&EditInput> = edits.iter().collect();
        apply_edits(&mut editor, &refs).expect("applies");
        assert_eq!(
            accounts_text(&editor, &accounts),
            "commodity $1,000.00\n; the house, at cost\naccount assets:home:cost  ; type: A\naccount assets:bank  ; type: A\naccount expenses:coffee  ; type: X\n"
        );
    }

    #[test]
    fn an_account_still_in_use_is_not_removed() {
        let (mut editor, _) = split_books();
        let remove = EditInput::RemoveAccount {
            account: "assets:home:unrealized".into(),
        };
        let error = apply_edits(&mut editor, &[&remove]).expect_err("still used");
        assert!(
            error.contains("1 posting(s) would still use assets:home:unrealized"),
            "{error}"
        );
        let unknown = EditInput::RemoveAccount {
            account: "assets:boat".into(),
        };
        let error = apply_edits(&mut editor, &[&unknown]).expect_err("not declared");
        assert!(
            error.contains("no account directive declares assets:boat"),
            "{error}"
        );
    }

    #[test]
    fn edit_line_is_refused_outside_the_books_and_inside_transactions() {
        let (mut editor, _) = split_books();
        let line = |file: &str, line: usize, old: &str, new: &str| EditInput::EditLine {
            file: file.into(),
            line,
            old: old.into(),
            new: new.into(),
        };
        for (edit, expected) in [
            (
                line("../etc/passwd", 1, "root", ""),
                "is not one of the books' journal files",
            ),
            (
                line("notes.journal", 1, "x", ""),
                "is not one of the books' journal files",
            ),
            (
                line("main.journal", 4, "    assets:home:cost  $400,000.00", ""),
                "part of a transaction",
            ),
            (
                line("main.journal", 1, "include accounts.journal", ""),
                "not a comment",
            ),
            (
                line("accounts.journal", 1, "commodity $1,000.00", "; gone"),
                "not a comment",
            ),
            (
                line("accounts.journal", 2, "; something else", ""),
                "is \"; the house",
            ),
        ] {
            let error = apply_edits(&mut editor, &[&edit]).expect_err(expected);
            assert!(error.contains(expected), "{expected}: {error}");
            assert!(error.starts_with("edit 1 of 1 (edit_line"), "{error}");
        }
    }

    #[test]
    fn declarations_left_unused_are_named() {
        let (base, _) = split_books();
        let mut staged = base.clone();
        let delete = EditInput::Bulk {
            query: "desc:Revalue".into(),
            op: BulkOp::Delete,
        };
        apply_edits(&mut staged, &[&delete]).expect("applies");
        assert_eq!(
            left_unused(base.journal(), staged.journal()),
            ["assets:home:unrealized", "equity:unrealized:home"]
        );
    }

    #[test]
    fn a_declared_name_is_read_up_to_its_comment() {
        assert_eq!(
            declared_name("account assets:bank  ; type: A"),
            Some((8, "assets:bank"))
        );
        assert_eq!(declared_name("account  my bank\t; x"), Some((9, "my bank")));
        assert_eq!(declared_name("accounts x"), None);
        assert_eq!(declared_name("account"), None);
    }

    // -----------------------------------------------------------------------
    // What a proposal writes: amounts in either decimal mark, balancing,
    // accounts, commodities, and the exact journal text.
    // -----------------------------------------------------------------------

    /// `edit` applied to `books` in memory: the journal's new text.
    fn written(books: &str, edit: &EditInput) -> Result<String, String> {
        let mut editor =
            JournalEditor::from_text("/tmp/x.journal", books).map_err(|e| e.to_string())?;
        apply_edits(&mut editor, &[edit])?;
        Ok(editor.text())
    }

    fn add(postings: Vec<PostingInput>) -> EditInput {
        EditInput::AddTransaction {
            date: "2026-03-15".into(),
            description: "Corner Shop".into(),
            postings,
            comment: None,
        }
    }

    #[test]
    fn an_added_transaction_is_written_exactly() {
        let text = written(
            BOOKS,
            &EditInput::AddTransaction {
                date: "2026-03-15".into(),
                description: "Corner Shop".into(),
                postings: vec![
                    PostingInput {
                        account: "expenses:groceries".into(),
                        amount: Some("$12.50".into()),
                        comment: Some("receipt: 0042".into()),
                    },
                    posting("assets:cash", None),
                ],
                comment: Some("shop: corner".into()),
            },
        )
        .expect("applies");
        // Appended in date order; the inferred amount is written out.
        assert_eq!(
            text,
            "commodity $1,000.00\n\n2026-03-14 Apple\n    liabilities:card  -$30.21\n    \
             expenses:apple\n\n2026-03-15 Corner Shop  ; shop: corner\n    \
             expenses:groceries  $12.50  ; receipt: 0042\n    assets:cash         $-12.50\n"
        );
    }

    #[test]
    fn a_split_writes_exactly_the_new_postings_in_place() {
        let text = written(
            BOOKS,
            &EditInput::EditTransaction {
                index: 1,
                date: "2026-03-14".into(),
                description: "Apple".into(),
                ops: vec![OpInput::ReplacePostings {
                    postings: vec![1],
                    with: vec![
                        posting("expenses:icloud", Some("$2.99")),
                        posting("expenses:apps", Some("$27.22")),
                    ],
                }],
            },
        )
        .expect("applies");
        assert_eq!(
            text,
            "commodity $1,000.00\n\n2026-03-14 Apple\n    liabilities:card  -$30.21\n    \
             expenses:icloud  $2.99\n    expenses:apps    $27.22\n"
        );
    }

    #[test]
    fn decimal_comma_books_read_and_write_their_own_mark() {
        let books = "decimal-mark ,\ncommodity 1.000,00 EUR\n\n2026-03-14 Bakery\n    \
                     expenses:food  4,50 EUR\n    assets:cash\n";
        let euro = Ctx::of(&parse_journal(books, "test").expect("parses"), "");
        let read = |amount: &str| {
            one(&euro, amount, "expenses:food", None).map(|t| t.postings[0].amounts[0].quantity)
        };
        assert_eq!(read("2,99 EUR"), Ok(ledgeline_core::Dec::new(299, 2)));
        assert_eq!(
            read("1.234,50 EUR"),
            Ok(ledgeline_core::Dec::new(123_450, 2))
        );
        assert_eq!(read("-3 EUR"), Ok(ledgeline_core::Dec::new(-3, 0)));
        // A '.' as the decimal mark here would read as a thousands group.
        for misread in ["2.99 EUR", "1,234.50 EUR", "12.34.567 EUR"] {
            let error = read(misread).expect_err(misread);
            assert!(error.contains("ambiguous"), "{misread}: {error}");
        }
        let text = written(
            books,
            &add(vec![
                posting("expenses:food", Some("2,99 EUR")),
                posting("assets:cash", None),
            ]),
        )
        .expect("applies");
        assert!(
            text.ends_with(
                "2026-03-15 Corner Shop\n    expenses:food  2,99 EUR\n    assets:cash    -2,99 EUR\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn decimal_point_books_take_negatives_and_whole_amounts() {
        let read = |amount: &str| {
            one(&ctx(), amount, "expenses:a", None).map(|t| t.postings[0].amounts[0].quantity)
        };
        assert_eq!(read("$3"), Ok(ledgeline_core::Dec::new(3, 0)));
        assert_eq!(read("-$2.99"), Ok(ledgeline_core::Dec::new(-299, 2)));
        assert_eq!(read("$-2.99"), Ok(ledgeline_core::Dec::new(-299, 2)));
        assert_eq!(read("$1,000"), Ok(ledgeline_core::Dec::new(1_000, 0)));
    }

    #[test]
    fn balancing_and_missing_amounts() {
        // One amountless posting is inferred; two can't be.
        let two = written(
            BOOKS,
            &add(vec![posting("expenses:a", None), posting("assets:b", None)]),
        )
        .expect_err("two inferred");
        assert!(
            two.contains("more than one posting with no amount"),
            "{two}"
        );
        // Every amount given, not summing to zero: the editor refuses.
        let off = written(
            BOOKS,
            &add(vec![
                posting("expenses:a", Some("$1")),
                posting("assets:b", Some("$-2")),
            ]),
        )
        .expect_err("unbalanced");
        assert!(off.contains("does not balance"), "{off}");
        // A single posting with an amount can't balance either.
        assert!(written(BOOKS, &add(vec![posting("expenses:a", Some("$1"))])).is_err());
        assert!(written(BOOKS, &add(vec![])).is_err());
    }

    #[test]
    fn commodities_the_books_lack_or_mix_are_refused() {
        let error = written(
            BOOKS,
            &add(vec![
                posting("assets:broker", Some("10 AAPL @ $5")),
                posting("assets:b", None),
            ]),
        )
        .expect_err("no AAPL");
        assert!(error.contains("no commodity \"AAPL\""), "{error}");
        let bare = written(
            BOOKS,
            &add(vec![
                posting("expenses:a", Some("5")),
                posting("assets:b", None),
            ]),
        )
        .expect_err("no commodity");
        assert!(bare.contains("has no commodity"), "{bare}");

        let multi = "commodity $1,000.00\ncommodity 1.0000 AAPL\n\n2026-03-14 Apple\n    \
                     liabilities:card  -$30.21\n    expenses:apple\n";
        // At a cost it balances in dollars, and is written as given.
        let text = written(
            multi,
            &add(vec![
                posting("assets:broker", Some("10 AAPL @ $5")),
                posting("assets:bank", None),
            ]),
        )
        .expect("applies");
        assert!(
            text.ends_with(
                "2026-03-15 Corner Shop\n    assets:broker  10 AAPL @ $5\n    assets:bank    $-50\n"
            ),
            "{text}"
        );
        // Two commodities and no cost: the inferred posting would hold both,
        // which the editor won't write.
        let mixed = written(
            multi,
            &add(vec![
                posting("assets:broker", Some("10 AAPL")),
                posting("assets:x", Some("$5")),
                posting("assets:b", None),
            ]),
        )
        .expect_err("mixed");
        assert!(mixed.contains("multiple commodity"), "{mixed}");
    }

    /// An account the books never declared is written: the proposal's
    /// `hledger check accounts` (when the books passed it before) is what
    /// refuses it, at staging.
    #[test]
    fn an_undeclared_account_is_written_and_left_to_the_accounts_check() {
        let text = written(
            BOOKS,
            &add(vec![
                posting("expenses:nowhere", Some("$1")),
                posting("assets:b", None),
            ]),
        )
        .expect("applies");
        assert!(text.contains("    expenses:nowhere  $1\n"), "{text}");
    }

    #[test]
    fn a_description_is_only_a_description() {
        for description in [
            "Corner Shop ; date:2026-04-01",
            "Corner Shop ; recognition: r1",
            "* Corner Shop",
            "! Corner Shop",
            "(42) Corner Shop",
        ] {
            let error = written(
                BOOKS,
                &EditInput::AddTransaction {
                    date: "2026-03-15".into(),
                    description: description.into(),
                    postings: vec![posting("expenses:a", Some("$1")), posting("assets:b", None)],
                    comment: None,
                },
            )
            .expect_err(description);
            assert!(
                error.contains("not a description"),
                "{description}: {error}"
            );
        }
        // Renaming one to carry a comment is refused by the editor's read-back.
        let rename = written(
            BOOKS,
            &EditInput::EditTransaction {
                index: 1,
                date: "2026-03-14".into(),
                description: "Apple".into(),
                ops: vec![OpInput::SetDescription {
                    value: "Apple ; date:2026-05-01".into(),
                }],
            },
        );
        assert!(rename.is_err(), "{rename:?}");
        // Payee | note is an ordinary description.
        assert!(
            written(
                BOOKS,
                &EditInput::AddTransaction {
                    date: "2026-03-15".into(),
                    description: "Corner Shop | milk".into(),
                    postings: vec![posting("expenses:a", Some("$1")), posting("assets:b", None),],
                    comment: None,
                },
            )
            .is_ok()
        );
    }

    #[test]
    fn a_bulk_tag_never_sets_a_date() {
        for name in ["date", "date2"] {
            let error = written(
                BOOKS,
                &EditInput::Bulk {
                    query: "desc:Apple".into(),
                    op: BulkOp::SetTag {
                        name: name.into(),
                        value: Some("2026-04-01".into()),
                    },
                },
            )
            .expect_err(name);
            assert!(error.contains("move the transaction's date"), "{error}");
        }
        let text = written(
            BOOKS,
            &EditInput::Bulk {
                query: "desc:Apple".into(),
                op: BulkOp::SetTag {
                    name: "reviewed".into(),
                    value: Some("yes".into()),
                },
            },
        )
        .expect("applies");
        assert!(
            text.contains("2026-03-14 Apple  ; reviewed:yes\n"),
            "{text}"
        );
    }

    #[test]
    fn virtual_accounts_are_refused_everywhere_an_account_is_named() {
        for bad in ["(assets:cash)", "[assets:cash]"] {
            let set = written(
                BOOKS,
                &EditInput::EditTransaction {
                    index: 1,
                    date: "2026-03-14".into(),
                    description: "Apple".into(),
                    ops: vec![OpInput::SetPostingAccount {
                        posting: 1,
                        account: bad.into(),
                    }],
                },
            )
            .expect_err(bad);
            assert!(set.contains("virtual"), "{set}");
            let rename = written(
                BOOKS,
                &EditInput::Bulk {
                    query: "desc:Apple".into(),
                    op: BulkOp::RenameAccount {
                        from: "expenses:apple".into(),
                        to: bad.into(),
                    },
                },
            )
            .expect_err(bad);
            assert!(rename.contains("virtual"), "{rename}");
            let split = written(
                BOOKS,
                &EditInput::EditTransaction {
                    index: 1,
                    date: "2026-03-14".into(),
                    description: "Apple".into(),
                    ops: vec![OpInput::ReplacePostings {
                        postings: vec![1],
                        with: vec![posting(bad, Some("$30.21"))],
                    }],
                },
            )
            .expect_err(bad);
            assert!(split.contains("virtual"), "{split}");
        }
    }

    /// With no hledger to run (the test host has none, like iOS), the three
    /// `hledger check` commands are still answered, natively, by the same
    /// before/after rule: a new problem fails the proposal at its own line,
    /// and one the books already had doesn't.
    #[test]
    fn without_hledger_the_hledger_checks_run_natively() {
        let folder = tempfile::tempdir().expect("temp dir");
        let stage_on = |books: &str, postings: Vec<PostingInput>| -> Staged {
            let main = folder.path().join("main.journal");
            std::fs::write(&main, books).expect("writes");
            let state = crate::testing::host();
            *state.lock_editor().expect("editor slot") =
                Some(JournalEditor::open(&main).expect("opens"));
            let input = ProposalInput {
                title: "Lunch".into(),
                rationale: "test".into(),
                edits: vec![add(postings)],
                invariants: Vec::new(),
            };
            stage(&state, &input, None).expect("stages")
        };
        let verdicts = |staged: &Staged| -> Vec<(String, Option<bool>, String)> {
            staged
                .checks
                .iter()
                .filter(|check| check.name.starts_with("hledger check"))
                .map(|check| (check.name.clone(), check.ok, check.detail.clone()))
                .collect()
        };
        let declared = "account assets:bank\naccount expenses:food\ncommodity $1,000.00\n\n\
                        2026-03-14 Grocer\n    expenses:food  $30.21\n    assets:bank\n";

        let fine = stage_on(
            declared,
            vec![
                posting("expenses:food", Some("$5")),
                posting("assets:bank", None),
            ],
        );
        assert_eq!(
            verdicts(&fine),
            [
                ("hledger check".to_string(), Some(true), String::new()),
                (
                    "hledger check accounts".to_string(),
                    Some(true),
                    String::new()
                ),
                (
                    "hledger check commodities".to_string(),
                    Some(true),
                    String::new()
                ),
            ]
        );
        assert!(fine.approvable());

        let undeclared = stage_on(
            declared,
            vec![
                posting("expenses:nowhere", Some("$5")),
                posting("assets:bank", None),
            ],
        );
        let after = &undeclared.files[0].after;
        let line = after
            .lines()
            .position(|text| text.contains("expenses:nowhere"))
            .expect("written")
            + 1;
        let checks = verdicts(&undeclared);
        assert_eq!(checks[0].1, Some(true), "{checks:?}");
        assert_eq!(checks[2].1, Some(true), "{checks:?}");
        let (name, ok, detail) = &checks[1];
        assert_eq!(
            (name.as_str(), *ok),
            ("hledger check accounts", Some(false))
        );
        assert!(
            detail.starts_with(&format!("main.journal:{line}: "))
                && detail.contains("expenses:nowhere"),
            "{detail}"
        );
        assert!(!undeclared.approvable());

        // The books already post to an undeclared account: still failing
        // after is no fault of the proposal.
        let failing =
            format!("{declared}\n2026-03-15 Cafe\n    expenses:cafe  $4\n    assets:bank\n");
        let already = stage_on(
            &failing,
            vec![
                posting("expenses:nowhere", Some("$5")),
                posting("assets:bank", None),
            ],
        );
        assert_eq!(
            verdicts(&already)[1],
            (
                "hledger check accounts".to_string(),
                None,
                "already failing before this change".to_string()
            )
        );
        assert!(already.approvable());

        // Included CSV data is part of the books.
        std::fs::write(
            folder.path().join("bank.csv"),
            "date,description,amount\n2026-01-03,cafe,-4.50\n",
        )
        .expect("writes");
        std::fs::write(
            folder.path().join("bank.csv.rules"),
            "skip 1\nfields date, description, amount\ncurrency $\naccount1 assets:bank\n\
             account2 expenses:food\n",
        )
        .expect("writes");
        let on_csv = || {
            stage_on(
                &format!("include bank.csv\n{declared}"),
                vec![
                    posting("expenses:food", Some("$5")),
                    posting("assets:bank", None),
                ],
            )
        };
        let csv = on_csv();
        assert!(verdicts(&csv).iter().all(|(_, ok, _)| *ok == Some(true)));
        assert!(csv.approvable());
        assert_eq!(csv.files.len(), 1, "only the journal changes");

        // Rules that run a command: not read here, nor handed to hledger. Not
        // run, never passed, and not blocking.
        std::fs::write(
            folder.path().join("bank.csv.rules"),
            "source | fetch\nfields date, description, amount\n",
        )
        .expect("writes");
        let csv = on_csv();
        let checks = verdicts(&csv);
        assert_eq!(checks.len(), 3, "{checks:?}");
        for (name, ok, detail) in &checks {
            assert_eq!(*ok, None, "{name}");
            assert!(
                detail.starts_with("not run: ") && detail.contains("a command"),
                "{name}: {detail}"
            );
        }
        assert!(csv.approvable());
    }
}
