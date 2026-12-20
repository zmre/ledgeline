//! `hledger balance`: each account's change (or balance) over the report's
//! columns, as hledger 2.0.99 computes it (its `MultiBalanceReport`, which
//! the one-column report shares).
//!
//! What it does, checked on hledger 2.0.99, 2026-12-19:
//!
//! - **Postings, one at a time.** The query selects postings
//!   ([`Query::matches_as`](crate::query::Query::matches_as)), dated by
//!   their own date (a posting's `date:` tag, else its transaction's; with
//!   `--date2` the secondary dates), and `-C`/`-P`/`-U` read a posting's
//!   own mark, else its transaction's. Positive `cur:` and `amt:` terms
//!   also keep only the matching amounts of a posting
//!   ([`Query::keeps_amount`](crate::query::Query::keeps_amount)); an
//!   amountless posting counts as a zero. `type:` reads hledger's account
//!   types ([`super::load::account_types`]). A `date2:` term is refused:
//!   hledger moves it out of the query into the report period.
//! - **Columns** come from [`ReportOptions::span`]. A posting after `-e`
//!   but inside the last column (which always runs to a whole interval)
//!   counts. `-H` starts each account from everything before the first
//!   column, `--cumulative` from the first column.
//! - **The shape:** with an interval, hledger's periodic report
//!   ([`json::PeriodicReport`]); without one (whatever else is given:
//!   `-H`, `--pivot`, `-T`, `-A`) the one-column [`json::BalanceReport`],
//!   whose amount is the row total. `--transpose` and `--summary-only`
//!   change only how hledger lays the table out as text: its JSON is the
//!   same, so they change nothing here.
//! - **Row totals** add the columns, or with `-H`/`--cumulative` are the
//!   last column; **averages** divide that sum by the number of columns.
//!   The totals row adds every selected posting, shown or not.
//! - **`--pivot F[:G…]`** names each posting by its fields' values joined
//!   with `:`, an empty value as `-`; `status` is the transaction's mark.
//!   Account and `type:` terms match the pivoted name or the posting's own
//!   account.
//! - **`--depth`** folds deeper accounts into their parent at the limit
//!   (with 0, into one `...` row); `--drop N` drops the first N components
//!   from the names shown (`...` when none are left).
//! - **`-%`** shows each cell as a percentage of its column's total.
//!
//! The account tree, which accounts are shown and their order: [`tree`].
//! `--budget`: [`budget`].

pub(super) mod amounts;
mod budget;
mod tree;

use crate::hledger::json;
use crate::model::{Journal, Posting, PostingType, Status, Transaction};
use crate::report_options::{
    Accumulation, Calculation, DateSpan, JournalDates, Layout, PivotField, ReportOptions,
};
use crate::reports::mixed_amount::MixedAmount;

use super::{Answer, CommandError};
use amounts::{Precisions, Styles};
use tree::{Node, Row, Shape};

/// `hledger balance` over `files` (one per `-f`, in order): an
/// [`Answer::Balance`] without an interval, else an
/// [`Answer::PeriodicBalance`]; with `--budget`, an [`Answer::Budget`].
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `balance` yet (see [`refuse_options`]); [`CommandError::Invalid`]
/// where hledger refuses too (`-%` over several commodities); otherwise
/// what [`super::load`] refuses.
pub fn balance(files: &[&Journal], options: &ReportOptions) -> Result<Answer, CommandError> {
    refuse_options(options)?;
    if let Calculation::Budget(pattern) = &options.calculation {
        return budget::budget(files, options, pattern.as_deref());
    }
    let journal = super::load(files, options)?;
    let span = options.span(&JournalDates::of_journal(&journal, options.date2))?;
    // A span with no days still has one column, with no dates and no
    // postings, where `--declared -E` lists the declared accounts.
    let columns = span.columns();
    let width = columns.len().max(1);
    let styles = if options.calculation == Calculation::Count {
        Styles::counting()
    } else {
        Styles::of(&journal)
    };
    let shape = Shape {
        tree: options.layout == Layout::Tree,
        empty: options.empty,
        drop: options.drop,
        depth: &options.depth,
    };
    let mut root = Node::root(width);
    for selected in select(&journal, options, columns)? {
        let node = root.account_mut(&clip(&selected.account, options));
        let balances = match selected.column {
            Some(k) => &mut node.cols[k],
            None => &mut node.pre,
        };
        amounts::add(&mut balances.excl, &selected.amount)?;
        balances.excl_precisions.merge(&selected.precisions);
        balances.postings += 1;
    }
    root.sum_inclusive()?;
    root.accumulate(options.accumulation)?;
    if options.invert {
        root.invert()?;
    }
    root.mark_boring(&shape);
    if options.declared && options.empty {
        root.add_declared(&declared_accounts(&journal, options));
    }
    root.set_declarations(&journal.accounts);
    let mut rows = match (options.sort_amount, shape.tree) {
        (true, true) => {
            root.sort_by_amount(options.accumulation)?;
            report_rows(&root, &shape, options)?
        }
        (true, false) => {
            let mut rows = report_rows(&root, &shape, options)?;
            rows.sort_by(|a, b| {
                amounts::compare(&b.total, &a.total).then_with(|| a.row.name.cmp(&b.row.name))
            });
            rows
        }
        (false, _) => {
            root.sort_by_declaration();
            report_rows(&root, &shape, options)?
        }
    };
    let mut totals = totalled(
        Row {
            name: String::new(),
            display: String::new(),
            indent: 0,
            cells: root.cols.iter().map(|col| col.incl.clone()).collect(),
        },
        options,
    )?;
    if options.percent {
        for row in &mut rows {
            row.percent_of(&totals)?;
        }
        let whole = totals.clone();
        totals.percent_of(&whole)?;
    }
    Ok(answer(options, columns, &rows, &totals, &styles))
}

/// What `balance` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    let calculation = match &options.calculation {
        Calculation::Sum => None,
        Calculation::Budget(_) => {
            budget::refuse_options(options)?;
            None
        }
        Calculation::Count => None,
        Calculation::ValueChange => Some("balance --valuechange"),
        Calculation::Gain => Some("balance --gain"),
    };
    let pivot = options
        .pivot
        .iter()
        .flatten()
        .find_map(|field| match field {
            PivotField::Amount => Some("balance --pivot on amt"),
            PivotField::Cost => Some("balance --pivot on cost"),
            PivotField::Tag(name) if name == "type" => Some("balance --pivot on the type tag"),
            _ => None,
        });
    let refused = [
        (calculation.is_some(), calculation.unwrap_or_default()),
        (
            options.cost.is_some(),
            "balance with costs (-B, --value=cost)",
        ),
        (
            options.valuation.is_some(),
            "balance with market values (-V, -X, --value)",
        ),
        (options.infer_costs, "--infer-costs"),
        (options.infer_equity, "--infer-equity"),
        (options.lots, "balance --lots"),
        (options.related, "balance --related (-r)"),
        (pivot.is_some(), pivot.unwrap_or_default()),
        (
            options.depth.rules.iter().any(|rule| rule.depth == 0),
            "a per-account depth of 0",
        ),
        // hledger's balance takes `date2:` out of the query: without
        // --date2 it is ignored, with it it narrows the report period.
        // Checked on hledger 2.0.99, 2026-12-20.
        (options.query.has_date2(), "balance with a date2: query"),
    ];
    if let Some((_, what)) = refused.iter().find(|(set, _)| *set) {
        return Err(CommandError::Unsupported((*what).to_string()));
    }
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// One selected posting: the account it counts in, its column (`None`
/// before the first), and the amounts it adds, with their precisions.
struct Selected {
    account: String,
    column: Option<usize>,
    amount: MixedAmount,
    precisions: Precisions,
}

/// The postings the report adds up, in journal order.
fn select(
    journal: &Journal,
    options: &ReportOptions,
    columns: &[DateSpan],
) -> Result<Vec<Selected>, CommandError> {
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return Ok(Vec::new());
    };
    let start = (options.accumulation != Accumulation::Historical).then_some(first.start.as_str());
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let commodity_tags = crate::wire::commodity_tag_map(&journal.commodity_tags);
    let tags_of = |posting: &Posting| {
        crate::wire::posting_tags_for_query(posting, &account_tags, &commodity_tags)
    };
    let types = super::load::account_types(journal);
    let type_of = |name: &str| types.account_type(name);
    let filters_amounts = options.query.filters_amounts();
    let mut selected = Vec::new();
    for txn in &journal.transactions {
        for posting in &txn.postings {
            if crate::lots::is_assertion_carrier(posting) {
                continue;
            }
            let date = posting_date(txn, posting, options.date2);
            if start.is_some_and(|start| date < start) || date >= last.end.as_str() {
                continue;
            }
            let status = if posting.status == Status::Unmarked {
                txn.status
            } else {
                posting.status
            };
            if !(options.statuses.is_empty() || options.statuses.contains(&status))
                || (options.real && posting.ptype != PostingType::Regular)
            {
                continue;
            }
            let tags = tags_of(posting);
            let (account, matched) = match &options.pivot {
                None => (
                    posting.account.0.clone(),
                    options
                        .query
                        .matches_as(txn, posting, &tags, &[&posting.account.0], &type_of),
                ),
                Some(fields) => {
                    let pivoted = pivot_name(txn, posting, fields, &tags_of)?;
                    let matched = options.query.matches_as(
                        txn,
                        posting,
                        &tags,
                        &[&pivoted, &posting.account.0],
                        &type_of,
                    );
                    (pivoted, matched)
                }
            };
            if !matched {
                continue;
            }
            let kept: Vec<_> = posting
                .amounts
                .iter()
                .filter(|amount| !filters_amounts || options.query.keeps_amount(amount))
                .collect();
            if filters_amounts && kept.is_empty() {
                continue;
            }
            let (amount, precisions) = if options.calculation == Calculation::Count {
                (amounts::count_one(), Precisions::default())
            } else {
                (amounts::of(kept.iter().copied())?, Precisions::of(kept))
            };
            let column = columns
                .partition_point(|column| column.start.as_str() <= date)
                .checked_sub(1);
            selected.push(Selected {
                account,
                column,
                amount,
                precisions,
            });
        }
    }
    Ok(selected)
}

/// The date a report places `posting` on: its own, else its transaction's;
/// with `--date2` the secondary dates first.
pub(super) fn posting_date<'a>(txn: &'a Transaction, posting: &'a Posting, date2: bool) -> &'a str {
    let primary = posting.date.as_deref().unwrap_or(&txn.date);
    if date2 {
        posting
            .date2
            .as_deref()
            .or(txn.date2.as_deref())
            .unwrap_or(primary)
    } else {
        primary
    }
}

/// `account` clipped to the report's depth: its first N components, or
/// `...` for a depth of 0.
pub(super) fn clip(account: &str, options: &ReportOptions) -> String {
    match options.depth.depth_for(account) {
        None => account.to_string(),
        Some(0) => "...".to_string(),
        Some(depth) => account.split(':').take(depth).collect::<Vec<_>>().join(":"),
    }
}

/// The declared accounts `--declared -E` adds: those the query's account,
/// `type:` and `tag:` terms accept, clipped to the depth.
fn declared_accounts(journal: &Journal, options: &ReportOptions) -> Vec<String> {
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let types = super::load::account_types(journal);
    journal
        .accounts
        .iter()
        .filter(|declaration| {
            let tags = crate::wire::inherited_account_tags(&declaration.name, &account_tags);
            let ty = types.account_type(&declaration.name.0);
            options
                .query
                .matches_account(&declaration.name.0, &tags, ty)
        })
        .map(|declaration| clip(&declaration.name.0, options))
        .collect()
}

/// A posting's `--pivot` name: each field's value, `-` when empty, joined
/// with `:`.
pub(super) fn pivot_name(
    txn: &Transaction,
    posting: &Posting,
    fields: &[PivotField],
    tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
) -> Result<String, CommandError> {
    let values = fields
        .iter()
        .map(|field| {
            let value = match field {
                PivotField::Status => match txn.status {
                    Status::Unmarked => String::new(),
                    Status::Pending => "!".to_string(),
                    Status::Cleared => "*".to_string(),
                },
                PivotField::Commodity => match posting.amounts.as_slice() {
                    [only] => only.commodity.0.clone(),
                    _ => String::new(),
                },
                other => super::print::pivot_value(txn, posting, other, tags_of)?,
            };
            Ok(if value.is_empty() {
                "-".to_string()
            } else {
                value
            })
        })
        .collect::<Result<Vec<_>, CommandError>>()?;
    Ok(values.join(":"))
}

/// A report row with its total and average.
#[derive(Debug, Clone)]
struct Totalled {
    row: Row,
    total: MixedAmount,
    average: MixedAmount,
}

impl Totalled {
    /// Every amount as a percentage of `whole`'s.
    fn percent_of(&mut self, whole: &Self) -> Result<(), CommandError> {
        for (cell, of) in self.row.cells.iter_mut().zip(&whole.row.cells) {
            *cell = amounts::percent(cell, of)?;
        }
        self.total = amounts::percent(&self.total, &whole.total)?;
        self.average = amounts::percent(&self.average, &whole.average)?;
        Ok(())
    }
}

/// The tree's rows, each with its total and average.
fn report_rows(
    root: &Node,
    shape: &Shape<'_>,
    options: &ReportOptions,
) -> Result<Vec<Totalled>, CommandError> {
    root.rows(shape)
        .into_iter()
        .map(|row| totalled(row, options))
        .collect()
}

/// `row` with its total (the sum of its cells, or with `-H` or
/// `--cumulative` the last one) and average (the sum over the columns).
fn totalled(row: Row, options: &ReportOptions) -> Result<Totalled, CommandError> {
    let sum = amounts::sum(&row.cells)?;
    let average = amounts::divide(&sum, row.cells.len())?;
    let total = match options.accumulation {
        Accumulation::Change => sum,
        Accumulation::Cumulative | Accumulation::Historical => {
            row.cells.last().cloned().unwrap_or_default()
        }
    };
    Ok(Totalled {
        row,
        total,
        average,
    })
}

/// The report in hledger's JSON shape for `options`: with an interval, one
/// date span per column (a span with no days has one, with no dates).
fn answer(
    options: &ReportOptions,
    columns: &[DateSpan],
    rows: &[Totalled],
    totals: &Totalled,
    styles: &Styles,
) -> Answer {
    if options.interval.is_none() {
        return Answer::Balance(json::BalanceReport {
            rows: rows
                .iter()
                .map(|row| json::BalanceRow {
                    name: row.row.name.clone(),
                    display_name: row.row.display.clone(),
                    indent: u32::try_from(row.row.indent).unwrap_or(u32::MAX),
                    amounts: styles.json(&row.total),
                })
                .collect(),
            total: styles.json(&totals.total),
        });
    }
    let periodic_row = |row: &Totalled, name: Option<String>| json::PeriodicRow {
        name,
        amounts: row.row.cells.iter().map(|cell| styles.json(cell)).collect(),
        total: styles.json(&row.total),
        average: styles.json_average(&row.average),
    };
    Answer::PeriodicBalance(json::PeriodicReport {
        dates: if columns.is_empty() {
            vec![json::Span::default()]
        } else {
            columns
                .iter()
                .map(|column| json::Span {
                    start: Some(column.start.clone()),
                    end: Some(column.end.clone()),
                })
                .collect()
        },
        rows: rows
            .iter()
            .map(|row| periodic_row(row, Some(row.row.name.clone())))
            .collect(),
        totals: periodic_row(totals, None),
    })
}

#[cfg(test)]
mod tests;
