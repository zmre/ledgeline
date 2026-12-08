//! A host tool's table, kept as a dataset (plan 57 §8): the same path the
//! built-in read tools take, so the model gets an id and a preview, the
//! results pane can show it, and `transform` works on it. Amounts stay
//! exact ([`Dec`]); the model never does the arithmetic.

use ledgeline_core::Dec;

use super::{ToolContext, ToolOutput};
use crate::datasets::{Cell, Column, Kind, Mixed, Table};

/// What a column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Text,
    /// `YYYY-MM-DD`.
    Date,
    Account,
    Amount,
    Int,
}

/// One cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCell {
    Empty,
    Text(String),
    /// `YYYY-MM-DD`.
    Date(String),
    /// An exact amount in one or more commodities, in order.
    Amount(Vec<(String, Dec)>),
    Int(i64),
}

/// A table a host tool made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTable {
    pub title: String,
    pub columns: Vec<(String, ColumnKind)>,
    pub rows: Vec<Vec<HostCell>>,
    /// How it was made, one step per line (shown under every view).
    pub provenance: Vec<String>,
    /// The command line that reproduces it, when there is one.
    pub command: Option<String>,
}

/// Keep `table` as one of the session's datasets and answer with `lead`
/// (also the chat's line for the call) and a preview within the budget.
/// A host table has no recipe: it can't be saved as a report.
#[must_use]
pub fn keep(ctx: &ToolContext, table: HostTable, lead: Option<String>) -> ToolOutput {
    let columns = table
        .columns
        .into_iter()
        .map(|(name, kind)| Column {
            name,
            kind: match kind {
                ColumnKind::Text => Kind::Text,
                ColumnKind::Date => Kind::Date,
                ColumnKind::Account => Kind::Account,
                ColumnKind::Amount => Kind::Amount,
                ColumnKind::Int => Kind::Int,
            },
        })
        .collect();
    let rows = table
        .rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| match cell {
                    HostCell::Empty => Cell::Empty,
                    HostCell::Text(text) => Cell::Text(text),
                    HostCell::Date(date) => Cell::Date(date),
                    HostCell::Amount(parts) => Cell::Amount(Mixed(parts)),
                    HostCell::Int(n) => Cell::Int(n),
                })
                .collect()
        })
        .collect();
    let max_rows = ctx.budget.max_rows;
    super::books::dataset_output_led(
        ctx,
        Table {
            title: table.title,
            columns,
            rows,
            provenance: table.provenance,
            command: table.command,
            origin: None,
        },
        lead,
        max_rows,
    )
}
