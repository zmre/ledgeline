//! Building a [`DataTable`] from hledger's `-O json`, through the shared
//! typed decoder (`ledgeline_core::hledger::json`), so amounts stay exact.

use ledgeline_core::hledger::json::{
    self, AregisterRow, BalanceReport, BudgetCell, BudgetReport, CompoundReport, PeriodicReport,
    PeriodicRow, PostingKind, RegisterRow, Span, Transaction,
};
use serde::de::DeserializeOwned;
use thiserror::Error;

use super::{
    Cell, Column, DataTable, Detail, Mixed, Period, Quantity, Row, Section, Show, Styles, TableKind,
};
use crate::spec::{HledgerCommand, HledgerSpec};

/// Why hledger's output couldn't become a table.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TableError {
    /// The JSON wasn't the shape the command writes.
    #[error("hledger's JSON could not be read as a {what} report: {message}")]
    Json {
        /// The shape expected.
        what: &'static str,
        /// serde's reason.
        message: String,
    },
}

/// The row-name heading when nothing more specific applies.
const ACCOUNT: &str = "Account";

impl DataTable {
    /// The table for `spec`'s hledger output. The command (and, for
    /// `balance`, the JSON's own shape and `--budget`) picks the decoder;
    /// `-T`, `-A`, `-N` and `--pivot` set [`Show`] and the row heading.
    ///
    /// # Errors
    /// [`TableError::Json`] when the output isn't the JSON that command writes.
    pub fn from_hledger_json(spec: &HledgerSpec, json: &[u8]) -> Result<Self, TableError> {
        let has = |long: &str| spec.flags.iter().any(|f| f.flag.long == long);
        let show = Show::of_spec(spec);
        // The last calculation flag wins, in the shape of hledger's answer too.
        let budget = spec
            .flags
            .iter()
            .rev()
            .map(|f| f.flag.long)
            .find(|long| matches!(*long, "sum" | "budget" | "count" | "valuechange" | "gain"))
            == Some("budget");
        let table = match spec.command {
            HledgerCommand::Balance => {
                let object = json
                    .iter()
                    .find(|b| !b.is_ascii_whitespace())
                    .is_some_and(|b| *b == b'{');
                match (object, budget) {
                    (false, _) => Self::from_balance(&decode(json, "balance")?, show),
                    (true, false) => Self::from_periodic(&decode(json, "periodic balance")?, show),
                    (true, true) => Self::from_budget(&decode(json, "budget")?, show),
                }
            }
            HledgerCommand::Register => Self::from_register(
                &decode::<Vec<RegisterRow>>(json, "register")?,
                has("average"),
            ),
            HledgerCommand::Aregister => {
                Self::from_aregister(&decode::<Vec<AregisterRow>>(json, "aregister")?)
            }
            HledgerCommand::Print => {
                Self::from_transactions(&decode::<Vec<Transaction>>(json, "print")?)
            }
            HledgerCommand::BalanceSheet
            | HledgerCommand::BalanceSheetEquity
            | HledgerCommand::IncomeStatement
            | HledgerCommand::Cashflow => Self::from_compound(&decode(json, "compound")?, show),
        };
        Ok(table.with_pivot_header(spec))
    }

    /// This table with `spec`'s `--pivot` field (the last one given) as its
    /// row header, as hledger names the column it pivoted. `aregister`
    /// keeps its own.
    #[must_use]
    pub fn with_pivot_header(self, spec: &HledgerSpec) -> Self {
        let pivot = spec
            .flags
            .iter()
            .rev()
            .find(|f| f.flag.long == "pivot")
            .and_then(|f| f.value.clone());
        match pivot {
            Some(field) if self.kind != TableKind::Aregister => Self {
                row_header: field,
                ..self
            },
            _ => self,
        }
    }

    /// A plain `balance` (no interval): one `Amount` column.
    #[must_use]
    pub fn from_balance(report: &BalanceReport, show: Show) -> Self {
        let mut styles = Styles::default();
        let rows: Vec<Row> = report
            .rows
            .iter()
            .map(|row| Row {
                name: row.name.clone(),
                label: row.display_name.clone(),
                depth: Some(row.indent),
                section: None,
                fields: Vec::new(),
                detail: None,
                cells: vec![Cell::amount(mixed(&row.amounts, &mut styles))],
                total: None,
                average: None,
            })
            .collect();
        let totals = Row {
            cells: vec![Cell::amount(mixed(&report.total, &mut styles))],
            ..named_row("Total")
        };
        // hledger shortens a tree row's name to its last segments: that is
        // tree mode however it was asked for (a config file's `--tree`).
        let shortened = rows.iter().any(|row| row.label != row.name);
        Self {
            kind: TableKind::Balance,
            title: None,
            row_header: ACCOUNT.to_string(),
            fields: Vec::new(),
            columns: vec![named_column("Amount")],
            rows,
            sections: Vec::new(),
            totals: Some(totals),
            show: Show {
                row_total: false,
                row_average: false,
                tree: show.tree || shortened,
                ..show
            },
            styles,
            converted: None,
        }
    }

    /// A periodic `balance`: one column per period.
    #[must_use]
    pub fn from_periodic(report: &PeriodicReport, show: Show) -> Self {
        let mut styles = Styles::default();
        let columns = period_columns(&report.dates);
        let width = columns.len();
        let rows = report
            .rows
            .iter()
            .map(|row| periodic_row(row, width, None, &mut styles))
            .collect();
        let totals = Row {
            name: "Total".to_string(),
            label: "Total".to_string(),
            ..periodic_row(&report.totals, width, None, &mut styles)
        };
        Self {
            kind: TableKind::Periodic,
            title: None,
            row_header: ACCOUNT.to_string(),
            fields: Vec::new(),
            columns,
            rows,
            sections: Vec::new(),
            totals: Some(totals),
            show,
            styles,
            converted: None,
        }
    }

    /// `balance --budget`: each cell the actual and the goal.
    #[must_use]
    pub fn from_budget(report: &BudgetReport, show: Show) -> Self {
        let mut styles = Styles::default();
        let columns = period_columns(&report.dates);
        let width = columns.len();
        let row = |r: &PeriodicRow<BudgetCell>, styles: &mut Styles| {
            let name = r.name.clone().unwrap_or_else(|| "Total".to_string());
            Row {
                label: name.clone(),
                name,
                depth: None,
                section: None,
                fields: Vec::new(),
                detail: None,
                cells: fit(
                    r.amounts.iter().map(|c| budget_cell(c, styles)).collect(),
                    width,
                ),
                total: Some(budget_cell(&r.total, styles)),
                average: Some(budget_cell(&r.average, styles)),
            }
        };
        let rows = report.rows.iter().map(|r| row(r, &mut styles)).collect();
        let totals = row(&report.totals, &mut styles);
        Self {
            kind: TableKind::Budget,
            title: None,
            row_header: ACCOUNT.to_string(),
            fields: Vec::new(),
            columns,
            rows,
            sections: Vec::new(),
            totals: Some(totals),
            show,
            styles,
            converted: None,
        }
    }

    /// A compound report: its subreports become [`Section`]s, its totals the
    /// net row.
    #[must_use]
    pub fn from_compound(report: &CompoundReport, show: Show) -> Self {
        let mut styles = Styles::default();
        let columns = period_columns(&report.dates);
        let width = columns.len();
        let mut rows: Vec<Row> = Vec::new();
        let sections = report
            .subreports
            .iter()
            .enumerate()
            .map(|(index, sub)| {
                let start = rows.len();
                rows.extend(
                    sub.report
                        .rows
                        .iter()
                        .map(|row| periodic_row(row, width, Some(index), &mut styles)),
                );
                Section {
                    title: sub.title.clone(),
                    rows: start..rows.len(),
                    totals: Row {
                        name: "Total".to_string(),
                        label: "Total".to_string(),
                        ..periodic_row(&sub.report.totals, width, Some(index), &mut styles)
                    },
                    increases_total: sub.increases_total,
                }
            })
            .collect();
        let totals = Row {
            name: "Net".to_string(),
            label: "Net".to_string(),
            ..periodic_row(&report.totals, width, None, &mut styles)
        };
        Self {
            kind: TableKind::Compound,
            title: Some(report.title.clone()),
            row_header: ACCOUNT.to_string(),
            fields: Vec::new(),
            columns,
            rows,
            sections,
            totals: Some(totals),
            show,
            styles,
            converted: None,
        }
    }

    /// `register`: one row per posting, `Amount` and `Total` (`Average`
    /// with `-A`) columns. hledger writes the date and description on a
    /// transaction's first posting only; every row here carries them in its
    /// [`Detail`].
    #[must_use]
    pub fn from_register(lines: &[RegisterRow], average: bool) -> Self {
        let mut styles = Styles::default();
        let mut current: Option<(usize, String, String)> = None;
        let rows = lines
            .iter()
            .map(|line| {
                if let Some(date) = &line.date {
                    let next = current.as_ref().map_or(0, |(n, ..)| n + 1);
                    current = Some((
                        next,
                        date.clone(),
                        line.description.clone().unwrap_or_default(),
                    ));
                }
                let (transaction, date, description) = current.clone().unwrap_or_default();
                Row {
                    fields: Vec::new(),
                    detail: Some(Detail {
                        date,
                        description,
                        code: String::new(),
                        transaction,
                    }),
                    cells: vec![
                        Cell::amount(mixed(&line.posting.amount, &mut styles)),
                        Cell::amount(mixed(&line.running, &mut styles)),
                    ],
                    ..posting_row(&line.posting.account, line.posting.kind)
                }
            })
            .collect();
        detail_table(
            TableKind::Register,
            ACCOUNT,
            &["Amount", if average { "Average" } else { "Total" }],
            rows,
            styles,
        )
    }

    /// `aregister`: one row per transaction, `Change` and `Balance` columns;
    /// the row name is the other accounts.
    #[must_use]
    pub fn from_aregister(lines: &[AregisterRow]) -> Self {
        let mut styles = Styles::default();
        let rows = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let name = line.other_accounts.join(", ");
                Row {
                    label: name.clone(),
                    name,
                    depth: None,
                    section: None,
                    fields: Vec::new(),
                    detail: Some(detail(&line.transaction, index)),
                    cells: vec![
                        Cell::amount(mixed(&line.change, &mut styles)),
                        Cell::amount(mixed(&line.balance, &mut styles)),
                    ],
                    total: None,
                    average: None,
                }
            })
            .collect();
        detail_table(
            TableKind::Aregister,
            "Other accounts",
            &["Change", "Balance"],
            rows,
            styles,
        )
    }

    /// `print`: one row per posting, an `Amount` column.
    #[must_use]
    pub fn from_transactions(transactions: &[Transaction]) -> Self {
        let mut styles = Styles::default();
        let rows = transactions
            .iter()
            .enumerate()
            .flat_map(|(index, txn)| {
                txn.postings
                    .iter()
                    .map(move |posting| (index, txn, posting))
            })
            .map(|(index, txn, posting)| Row {
                fields: Vec::new(),
                detail: Some(detail(txn, index)),
                cells: vec![Cell::amount(mixed(&posting.amount, &mut styles))],
                ..posting_row(&posting.account, posting.kind)
            })
            .collect();
        detail_table(TableKind::Transactions, ACCOUNT, &["Amount"], rows, styles)
    }
}

impl Show {
    /// What `spec`'s flags ask hledger to show: `-T`, `-A`, not `-N`, the
    /// LAST of `-t`/`-l` (as on hledger's command line), and whether the
    /// columns are balances.
    #[must_use]
    pub fn of_spec(spec: &HledgerSpec) -> Self {
        let has = |long: &str| spec.flags.iter().any(|f| f.flag.long == long);
        let tree = spec
            .flags
            .iter()
            .rev()
            .find(|f| f.flag.long == "tree" || f.flag.long == "flat")
            .is_some_and(|f| f.flag.long == "tree");
        Self {
            row_total: has("row-total"),
            row_average: has("average"),
            grand_total: !has("no-total"),
            tree,
            balances: spec.shows_balances(),
        }
    }
}

fn decode<T: DeserializeOwned>(json: &[u8], what: &'static str) -> Result<T, TableError> {
    serde_json::from_slice(json).map_err(|error| TableError::Json {
        what,
        message: error.to_string(),
    })
}

/// A mixed amount, learning each commodity's style on the way.
fn mixed(amounts: &json::MixedAmount, styles: &mut Styles) -> Mixed {
    Mixed::new(amounts.iter().map(|amount| {
        if let Some(style) = &amount.style {
            styles.learn(&amount.commodity, style);
        }
        Quantity {
            commodity: amount.commodity.clone(),
            value: amount.quantity,
        }
    }))
}

fn budget_cell(cell: &BudgetCell, styles: &mut Styles) -> Cell {
    Cell {
        value: cell
            .actual
            .as_ref()
            .map(|a| mixed(a, styles))
            .unwrap_or_default(),
        goal: cell.budget.as_ref().map(|b| mixed(b, styles)),
    }
}

fn period_columns(dates: &[Span]) -> Vec<Column> {
    dates
        .iter()
        .map(|span| Column {
            label: span.label(),
            period: Some(Period {
                start: span.start.clone(),
                end: span.end.clone(),
            }),
            unsummed: false,
        })
        .collect()
}

fn named_column(label: &str) -> Column {
    Column {
        label: label.to_string(),
        period: None,
        unsummed: false,
    }
}

fn named_row(name: &str) -> Row {
    Row {
        name: name.to_string(),
        label: name.to_string(),
        depth: None,
        section: None,
        fields: Vec::new(),
        detail: None,
        cells: Vec::new(),
        total: None,
        average: None,
    }
}

/// One periodic row. A totals row (no name) is named by the caller.
fn periodic_row(
    row: &PeriodicRow,
    width: usize,
    section: Option<usize>,
    styles: &mut Styles,
) -> Row {
    let name = row.name.clone().unwrap_or_default();
    Row {
        label: name.clone(),
        name,
        depth: None,
        section,
        fields: Vec::new(),
        detail: None,
        cells: fit(
            row.amounts
                .iter()
                .map(|a| Cell::amount(mixed(a, styles)))
                .collect(),
            width,
        ),
        total: Some(Cell::amount(mixed(&row.total, styles))),
        average: Some(Cell::amount(mixed(&row.average, styles))),
    }
}

/// Exactly `width` cells: the grid invariant holds even if hledger ever sent
/// a ragged row (missing cells read as zero).
fn fit(mut cells: Vec<Cell>, width: usize) -> Vec<Cell> {
    cells.resize_with(width, Cell::default);
    cells
}

/// A posting's row, labelled as hledger shows it: `(virtual)`,
/// `[balanced virtual]`.
fn posting_row(account: &str, kind: PostingKind) -> Row {
    let label = match kind {
        PostingKind::Real => account.to_string(),
        PostingKind::Virtual => format!("({account})"),
        PostingKind::BalancedVirtual => format!("[{account}]"),
    };
    Row {
        label,
        ..named_row(account)
    }
}

fn detail(txn: &Transaction, transaction: usize) -> Detail {
    Detail {
        date: txn.date.clone(),
        description: txn.description.clone(),
        code: txn.code.clone(),
        transaction,
    }
}

fn detail_table(
    kind: TableKind,
    row_header: &str,
    columns: &[&str],
    rows: Vec<Row>,
    styles: Styles,
) -> DataTable {
    DataTable {
        kind,
        title: None,
        row_header: row_header.to_string(),
        fields: Vec::new(),
        columns: columns.iter().map(|c| named_column(c)).collect(),
        rows,
        sections: Vec::new(),
        totals: None,
        show: Show {
            row_total: false,
            row_average: false,
            grand_total: false,
            tree: false,
            balances: false,
        },
        styles,
        converted: None,
    }
}
