//! `totals` without hledger (on iOS, where there is no hledger to
//! run): the same sums from the books in memory, shaped as the dataset the
//! hledger path builds from `hledger balance -O json`.
//!
//! As `hledger balance` (flat) reads them: each account's own postings,
//! rolled up to `depth`; or grouped by payee or description; per period when
//! an interval is asked for, every period from the first to the last shown;
//! rows that are zero throughout left out; by name, or largest first. The
//! postings are picked exactly as `transactions` picks them ([`super::find`]'s
//! selection, dates, description and tag), so the two tools agree.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use ledgeline_core::model::{Journal, Posting, Transaction};

use super::{Selection, Span, TotalsPlan, account_tags, tagged};
use crate::datasets::{Cell, Column, Kind, Mixed};
use crate::tools::ToolError;

/// The period a date falls in, labelled as the hledger path labels it
/// (`2026-03`, `2026Q1`, `2026`), or one bucket with no interval.
fn bucket(interval: Option<&str>, date: NaiveDate) -> String {
    match interval {
        Some("monthly") => format!("{}-{:02}", date.year(), date.month()),
        Some("quarterly") => format!("{}Q{}", date.year(), (date.month() - 1) / 3 + 1),
        Some("yearly") => date.year().to_string(),
        _ => String::new(),
    }
}

/// Every period label from `first` to `last`, both included.
fn buckets(interval: Option<&str>, first: NaiveDate, last: NaiveDate) -> Vec<String> {
    let step = match interval {
        Some("monthly") => 1,
        Some("quarterly") => 3,
        Some("yearly") => 12,
        _ => return vec![String::new()],
    };
    let index = |date: NaiveDate| date.year() * 12 + date.month0() as i32;
    let (start, end) = (index(first), index(last));
    let start = start - start.rem_euclid(step);
    (start..=end)
        .step_by(step as usize)
        .filter_map(|month| {
            NaiveDate::from_ymd_opt(month.div_euclid(12), month.rem_euclid(12) as u32 + 1, 1)
        })
        .map(|date| bucket(interval, date))
        .fold(Vec::new(), |mut labels, label| {
            if labels.last() != Some(&label) {
                labels.push(label);
            }
            labels
        })
}

fn day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// A row's name: the account (rolled up to `depth`), the payee (the
/// description before `|`), or the whole description.
fn row_name(by: &str, depth: Option<u32>, txn: &Transaction, posting: &Posting) -> String {
    match by {
        "payee" => txn
            .description
            .split('|')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string(),
        "description" => txn.description.clone(),
        _ => match depth {
            Some(depth) => posting
                .account
                .0
                .split(':')
                .take(depth.max(1) as usize)
                .collect::<Vec<_>>()
                .join(":"),
            None => posting.account.0.clone(),
        },
    }
}

fn posting_sum(posting: &Posting) -> Option<Mixed> {
    posting
        .amounts
        .iter()
        .try_fold(Mixed::default(), |sum, amount| {
            sum.add(&Mixed::single(&amount.commodity.0, amount.quantity))
        })
}

/// The first commodity's quantity, for "largest first".
fn size(mixed: &Mixed) -> ledgeline_core::Dec {
    mixed
        .0
        .first()
        .map_or(ledgeline_core::Dec::new(0, 0), |(_, quantity)| *quantity)
}

/// The sum of `amounts`; `None` on overflow.
fn add_all<'a>(amounts: impl IntoIterator<Item = &'a Mixed>) -> Option<Mixed> {
    amounts
        .into_iter()
        .try_fold(Mixed::default(), |sum, amount| sum.add(amount))
}

fn overflow() -> ToolError {
    ToolError("a total is too large to add up".to_string())
}

/// A dataset's columns and rows, and the grand total.
pub(super) type Summed = (Vec<Column>, Vec<Vec<Cell>>, Mixed);

/// The dataset's columns and rows, and the grand total.
///
/// # Errors
/// [`ToolError`] when a sum overflows.
pub(super) fn totals(
    journal: &Journal,
    plan: &TotalsPlan,
    selection: &Selection,
    depth: Option<u32>,
    largest_first: bool,
) -> Result<Summed, ToolError> {
    let interval = plan.interval;
    let tags = account_tags(journal);
    // Each posting is filtered and bucketed by ITS date — its own `date:`
    // tag, else the transaction's — as hledger (and so the desktop) does.
    let kept: Vec<(&Transaction, &Posting, NaiveDate)> = journal
        .transactions
        .iter()
        .filter(|txn| {
            plan.description
                .as_ref()
                .is_none_or(|want| txn.description.to_lowercase().contains(want))
        })
        .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
        .filter_map(|(txn, posting)| {
            let date = super::posting_date(txn, posting);
            plan.span
                .contains(date)
                .then(|| day(date))
                .flatten()
                .map(|date| (txn, posting, date))
        })
        .filter(|(_, posting, _)| selection.includes(&posting.account.0))
        .filter(|(txn, posting, _)| {
            plan.tag
                .as_ref()
                .is_none_or(|want| tagged(&tags, txn, posting, want))
        })
        .collect();

    // name → period → sum
    let mut sums: BTreeMap<String, BTreeMap<String, Mixed>> = BTreeMap::new();
    for (txn, posting, date) in &kept {
        let amount = posting_sum(posting).ok_or_else(overflow)?;
        let slot = sums
            .entry(row_name(plan.by, depth, txn, posting))
            .or_default()
            .entry(bucket(interval, *date))
            .or_default();
        *slot = slot.add(&amount).ok_or_else(overflow)?;
    }

    let periods = report_periods(interval, &plan.span, &kept);
    let mut rows: Vec<(String, Vec<Mixed>, Mixed)> = sums
        .into_iter()
        .map(|(name, by_period)| {
            let cells: Vec<Mixed> = periods
                .iter()
                .map(|period| {
                    by_period
                        .get(period)
                        .map(Mixed::nonzero)
                        .unwrap_or_default()
                })
                .collect();
            let total = add_all(&cells).ok_or_else(overflow)?.nonzero();
            Ok((name, cells, total))
        })
        .collect::<Result<Vec<_>, ToolError>>()?
        .into_iter()
        .filter(|(_, cells, _)| cells.iter().any(|cell| !cell.0.is_empty()))
        .collect();
    if largest_first {
        rows.sort_by(|a, b| size(&b.2).cmp(&size(&a.2)).then(a.0.cmp(&b.0)));
    }
    let grand = add_all(rows.iter().map(|(_, _, total)| total))
        .ok_or_else(overflow)?
        .nonzero();

    let label = Column {
        name: plan.by.to_string(),
        kind: Kind::Account,
    };
    let amount_column = |name: &str| Column {
        name: name.to_string(),
        kind: Kind::Amount,
    };
    if interval.is_none() {
        let columns = vec![label, amount_column("amount")];
        let rows = rows
            .into_iter()
            .map(|(name, _, total)| vec![Cell::Text(name), Cell::Amount(total)])
            .collect();
        return Ok((columns, rows, grand));
    }
    let several = periods.len() > 1;
    let columns = std::iter::once(label)
        .chain(periods.iter().map(|period| amount_column(period)))
        .chain(several.then(|| amount_column("total")))
        .collect();
    let column_totals = (0..periods.len())
        .map(|at| {
            add_all(rows.iter().map(|(_, cells, _)| &cells[at]))
                .map(|sum| sum.nonzero())
                .ok_or_else(overflow)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let line = |name: String, cells: Vec<Mixed>, total: Mixed| {
        std::iter::once(Cell::Text(name))
            .chain(cells.into_iter().map(Cell::Amount))
            .chain(several.then_some(Cell::Amount(total)))
            .collect::<Vec<_>>()
    };
    let rows = rows
        .into_iter()
        .map(|(name, cells, total)| line(name, cells, total))
        .chain(std::iter::once(line(
            "total".to_string(),
            column_totals,
            grand.clone(),
        )))
        .collect();
    Ok((columns, rows, grand))
}

/// The periods the report shows: from the asked-for start (else the first
/// posting) to the asked-for end (else the last posting).
fn report_periods(
    interval: Option<&str>,
    span: &Span,
    kept: &[(&Transaction, &Posting, NaiveDate)],
) -> Vec<String> {
    let first = span
        .from
        .as_deref()
        .and_then(day)
        .or_else(|| kept.iter().map(|(_, _, date)| *date).min());
    let last = span
        .to
        .as_deref()
        .and_then(day)
        .and_then(|to| to.pred_opt())
        .or_else(|| kept.iter().map(|(_, _, date)| *date).max());
    match (first, last) {
        (Some(first), Some(last)) if first <= last => buckets(interval, first, last),
        _ if interval.is_none() => vec![String::new()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{TotalsArgs, select};
    use super::*;

    const BOOKS: &str = "\
account expenses:food  ; essential: yes

2026-01-05 Whole Harvest | weekly shop
    expenses:food:groceries   $120.50
    assets:checking

2026-02-07 Corner Market
    expenses:food:groceries    $80.25
    assets:checking

2026-02-09 Cafe
    expenses:food:dining       $14.00
    liabilities:card

2026-04-01 Cinema
    expenses:fun               $20.00
    assets:checking
";

    fn run(arguments: serde_json::Value) -> Summed {
        run_on(BOOKS, arguments)
    }

    fn run_on(books: &str, arguments: serde_json::Value) -> Summed {
        let journal = ledgeline_core::parse_journal(books, "main.journal").expect("parses");
        let request: TotalsArgs = serde_json::from_value(arguments).expect("args");
        let today = NaiveDate::from_ymd_opt(2026, 6, 1).expect("date");
        let plan = request.check(today).expect("plan");
        let selection = select(&journal, &request.accounts).expect("selection");
        totals(
            &journal,
            &plan,
            &selection,
            request.depth,
            request.sort_by_amount == Some(true),
        )
        .expect("totals")
    }

    fn text(cells: &[Cell]) -> Vec<String> {
        cells
            .iter()
            .map(|cell| match cell {
                Cell::Text(text) => text.clone(),
                Cell::Amount(mixed) => mixed
                    .0
                    .iter()
                    .map(|(c, q)| format!("{c}{}", q.floating_point()))
                    .collect::<Vec<_>>()
                    .join("+"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// A posting dated with `date:` lands in ITS month, as hledger (and the
    /// desktop's reports) bucket it — not the transaction's.
    #[test]
    fn a_posting_date_decides_the_bucket() {
        let books = "\
2026-01-30 Card payment
    liabilities:card           $50.00  ; date: 2026-02-02
    assets:checking
";
        let (columns, rows, _) = run_on(
            books,
            serde_json::json!({"accounts": ["liabilities"], "interval": "monthly"}),
        );
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["account", "2026-02"], "February only, not January");
        let rows: Vec<Vec<String>> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(rows[0], ["liabilities:card", "$50"]);
    }

    #[test]
    fn monthly_totals_fill_every_month_and_end_with_a_total_row() {
        let (columns, rows, grand) =
            run(serde_json::json!({"accounts": ["food"], "interval": "monthly"}));
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["account", "2026-01", "2026-02", "total"]);
        let rows: Vec<Vec<String>> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(
            rows,
            [
                vec!["expenses:food:dining", "", "$14", "$14"],
                vec!["expenses:food:groceries", "$120.5", "$80.25", "$200.75"],
                vec!["total", "$120.5", "$94.25", "$214.75"],
            ]
        );
        assert_eq!(text(&[Cell::Amount(grand)]), ["$214.75"]);
    }

    #[test]
    fn a_period_without_postings_still_gets_its_column() {
        let (columns, _, _) = run(serde_json::json!({
            "accounts": ["expenses"], "period": "2026q1", "interval": "monthly", "depth": 1
        }));
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["account", "2026-01", "2026-02", "2026-03", "total"]);
    }

    #[test]
    fn depth_payees_tags_and_largest_first() {
        let (columns, rows, _) = run(serde_json::json!({"accounts": ["expenses"], "depth": 1}));
        assert_eq!(columns.len(), 2);
        assert_eq!(
            rows.iter().map(|r| text(r)).collect::<Vec<_>>(),
            [vec!["expenses", "$234.75"]]
        );

        let (columns, rows, _) = run(serde_json::json!({
            "accounts": ["expenses"], "by": "payee", "sort_by_amount": true
        }));
        assert_eq!(columns[0].name, "payee");
        let names: Vec<String> = rows.iter().map(|r| text(r)[0].clone()).collect();
        assert_eq!(names, ["Whole Harvest", "Corner Market", "Cinema", "Cafe"]);

        let (_, rows, grand) = run(serde_json::json!({"tag": "essential"}));
        assert_eq!(rows.len(), 2, "only the food postings inherit the tag");
        assert_eq!(text(&[Cell::Amount(grand)]), ["$214.75"]);
    }

    #[test]
    fn quarters_and_years_are_labelled_as_hledger_labels_them() {
        let (columns, _, _) =
            run(serde_json::json!({"interval": "quarterly", "accounts": ["expenses"]}));
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["account", "2026Q1", "2026Q2", "total"]);
        let (columns, _, _) =
            run(serde_json::json!({"interval": "yearly", "accounts": ["expenses"]}));
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["account", "2026"]);
    }
}
