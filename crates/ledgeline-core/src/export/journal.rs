//! Exporting transactions as a plain hledger journal: what the journal view
//! shows, written so `hledger -f export.journal` reads the same books.
//!
//! # What the file holds
//!
//! - A header comment: where it came from, when, and what was filtered.
//! - `decimal-mark` when the journal declared one, then a `commodity`
//!   directive for every commodity the exported transactions use — the
//!   declared style, or for an undeclared commodity the style its reports
//!   show ([`crate::journal_meta::report_styles`]). A file read on its own
//!   inherits no directive, and without them `1,000 EUR` is ambiguous.
//! - An `account` directive for every declared account the transactions post
//!   to (or sit under), with its comment and tags, so account types survive.
//!   An `alias:` tag is left out: the names are already canonical.
//! - The transactions, in `hledger print`'s order (date, then file order),
//!   each in the editor's canonical format ([`crate::edit::format_transaction`]),
//!   one blank line apart.
//!
//! # Canonical, not verbatim
//!
//! Every name is written as hledger reports it: account aliases and
//! `apply account` resolved, commodity aliases canonical. The file therefore
//! needs none of the directives that shaped the original, and reads the same
//! wherever it is put.
//!
//! # What is left out
//!
//! - Postings an `=` auto-posting rule or hledger 2's lot tracking generated.
//!   hledger regenerates lot postings on every read; rule postings belong to
//!   rules this file does not carry (read the original with `--auto` to see
//!   them).
//! - An amount the journal left for hledger to infer stays blank, so the
//!   transaction still balances itself.
//! - Balance assertions, when the export is not the whole journal: a filtered
//!   export lacks the postings an assertion counts, so it would fail. A
//!   balance assignment then writes the amount it computed instead.
//! - Price (`P`), periodic (`~`) and auto-posting (`=`) directives, and the
//!   comment lines above a transaction.

use crate::Dec;
use crate::display::format_dec;
use crate::edit::{format_transaction, render_commodity};
use crate::journal_meta::report_styles;
use crate::model::{
    AccountDeclaration, AmountStyle, Commodity, CommoditySide, Journal, Transaction,
};
use crate::reports::account_matches;
use std::collections::BTreeSet;

/// What the header says about an export, and whether it is the whole journal.
#[derive(Debug, Clone, Default)]
pub struct JournalExport<'a> {
    /// The journal's display name, when it has one.
    pub title: Option<&'a str>,
    /// The day the export was made (`YYYY-MM-DD`), for the header.
    pub exported_on: &'a str,
    /// One line per filter in force (`Dates: 2026-01-01 to 2026-03-31`), for
    /// the header. Empty: nothing was filtered.
    pub filters: Vec<String>,
}

impl JournalExport<'_> {
    /// Whether every transaction is exported, so assertions still hold.
    fn complete(&self) -> bool {
        self.filters.is_empty()
    }
}

/// `journal`'s transactions at `positions` (any order, each at most once) as
/// an hledger journal. See the module docs for what is written and why.
#[must_use]
pub fn hledger_journal(journal: &Journal, positions: &[u32], export: &JournalExport<'_>) -> String {
    // `hledger print`'s order: by date, ties in file (position) order.
    let mut ordered: Vec<&Transaction> = positions
        .iter()
        .copied()
        .collect::<BTreeSet<u32>>()
        .into_iter()
        .filter_map(|at| journal.transactions.get(at as usize))
        .collect();
    ordered.sort_by(|a, b| a.date.cmp(&b.date));
    let txns: Vec<Transaction> = ordered
        .into_iter()
        .map(|txn| exported(txn, export.complete()))
        .collect();

    let mut out = header(export, txns.len());
    let directives = directives(journal, &txns);
    if !directives.is_empty() {
        out.push('\n');
        out.push_str(&directives);
    }
    for txn in &txns {
        out.push('\n');
        out.push_str(&format_transaction(txn));
    }
    out
}

/// `txn` as the export writes it (see the module docs).
fn exported(txn: &Transaction, keep_assertions: bool) -> Transaction {
    let mut txn = txn.clone();
    txn.postings.retain(|posting| posting.generated.is_none());
    for posting in &mut txn.postings {
        if !keep_assertions {
            // A balance assignment's amount came from the running balance,
            // which a partial file cannot reproduce: write what it was.
            if posting.is_balance_assignment() {
                posting.elided = false;
            }
            posting.balance_assertion = None;
        }
        if posting.elided {
            posting.amounts.clear();
        }
        posting.account_as_written = None;
    }
    txn
}

fn header(export: &JournalExport<'_>, count: usize) -> String {
    let mut lines = vec![match export.title {
        Some(title) if !title.trim().is_empty() => {
            format!(
                "Exported from Ledgeline ({}) on {}",
                one_line(title),
                export.exported_on
            )
        }
        _ => format!("Exported from Ledgeline on {}", export.exported_on),
    }];
    let noun = if count == 1 {
        "transaction"
    } else {
        "transactions"
    };
    if export.complete() {
        lines.push(format!("Every transaction in the journal: {count} {noun}."));
    } else {
        lines.push(format!("{count} {noun} matching:"));
        lines.extend(
            export
                .filters
                .iter()
                .map(|filter| format!("  {}", one_line(filter))),
        );
        lines
            .push("Balance assertions are left out: a partial journal cannot satisfy them.".into());
    }
    lines.push(
        "Names are canonical (aliases and apply account resolved). Postings from = rules".into(),
    );
    lines.push("and lot tracking are left out; P, ~ and = directives are not exported.".into());
    let mut out = String::new();
    for line in lines {
        out.push_str("; ");
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn one_line(text: &str) -> String {
    text.split(['\n', '\r']).collect::<Vec<_>>().join(" ")
}

/// The `decimal-mark`, `commodity` and `account` directives `txns` need.
fn directives(journal: &Journal, txns: &[Transaction]) -> String {
    let mut out = String::new();
    if let Some(mark) = journal.decimal_mark {
        out.push_str(&format!("decimal-mark {mark}\n"));
    }
    let used = commodities(txns);
    if !used.is_empty() {
        let reported = report_styles(journal);
        for commodity in &used {
            let declared = journal
                .commodity_styles
                .iter()
                .find(|(name, _)| name == *commodity)
                .map(|(_, style)| style);
            if let Some(style) = declared.or_else(|| reported.get(*commodity)) {
                out.push_str(&commodity_directive(&commodity.0, style));
                out.push('\n');
            }
        }
    }
    let accounts: BTreeSet<&str> = txns
        .iter()
        .flat_map(|txn| &txn.postings)
        .map(|posting| posting.account.0.as_str())
        .collect();
    let declarations: Vec<&AccountDeclaration> = journal
        .accounts
        .iter()
        .filter(|declared| {
            accounts
                .iter()
                .any(|account| account_matches(&declared.name.0, account))
        })
        .collect();
    if !declarations.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        for declared in declarations {
            out.push_str(&account_directive(declared));
        }
    }
    out
}

/// Every commodity the amounts (and their costs) of `txns` are in, sorted.
fn commodities(txns: &[Transaction]) -> BTreeSet<&Commodity> {
    let mut used = BTreeSet::new();
    for amount in txns
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amounts)
    {
        used.insert(&amount.commodity);
        if let Some(cost) = amount.written_cost() {
            used.insert(&cost.amount.commodity);
        }
        if let Some(lot) = amount.lot.as_deref()
            && let Some(basis) = lot.cost.as_ref()
        {
            used.insert(&basis.amount.commodity);
        }
    }
    used
}

/// `commodity $1,000.00`: a thousand in `style`, so the side, spacing, marks,
/// grouping and precision are all stated. A whole-number style that groups
/// digits ends in its decimal mark (`commodity 1.000, EUR`), or hledger would
/// read the group mark as the decimal one; a style with no mark of its own (a
/// commodity written once, as `1,000,000 ACME`) ends in the one its groups
/// imply.
fn commodity_directive(commodity: &str, style: &AmountStyle) -> String {
    let thousand = Dec::new(1000 * 10_i128.pow(style.precision), style.precision);
    let mut number = format_dec(thousand, style, style.precision);
    if style.precision == 0
        && let Some(groups) = style.digit_groups.as_deref()
    {
        number.push(
            style
                .decimal_mark
                .unwrap_or_else(|| crate::parse::default_display_mark(Some(groups))),
        );
    }
    if commodity.is_empty() {
        return format!("commodity {number}");
    }
    let symbol = render_commodity(commodity);
    let space = if style.spaced { " " } else { "" };
    match style.side {
        CommoditySide::Left => format!("commodity {symbol}{space}{number}"),
        CommoditySide::Right => format!("commodity {number}{space}{symbol}"),
    }
}

/// `account NAME  ; comment`, with any further comment lines indented under
/// it. A declaration with aliases has its comment rebuilt from its tags,
/// without the `alias:` ones. So does an account declared more than once: one
/// directive carries every declaration's tags, the `type:` hledger takes first
/// (`AccountDeclaration::tags`), so the export declares it once and means the
/// same.
fn account_directive(declared: &AccountDeclaration) -> String {
    let comment = if declared.aliases.is_empty() && declared.repeats.is_empty() {
        declared.comment.trim_end_matches('\n').to_string()
    } else {
        declared
            .tags
            .iter()
            .filter(|(name, _)| name != "alias")
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = comment.split('\n');
    let mut out = format!("account {}", declared.name.0);
    if let Some(first) = lines.next()
        && !first.trim().is_empty()
    {
        out.push_str("  ; ");
        out.push_str(first.trim());
    }
    out.push('\n');
    for line in lines {
        out.push_str("    ; ");
        out.push_str(line.trim());
        out.push('\n');
    }
    out
}
