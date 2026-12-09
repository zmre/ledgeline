//! `Table group=FIELD` (plan 57 §2: `group` on detail reports): a detail
//! table's rows regrouped into [`Section`]s by one field, each with a
//! heading and a subtotal row, so [`DataTable::to_html`] and
//! [`DataTable::to_markdown`] draw them as they draw a ledger's accounts.
//!
//! - **Fields.** `account` (the row name: the posting's account, or with
//!   `--pivot` its pivot value; the table's row header names it too),
//!   `payee` (the description before a `|`), `description`, `date`, `month`,
//!   `year`, `code`, or any of [`DataTable::fields`] (an open item's
//!   `Number`, `Due`). Names are case-insensitive. Tags aren't in the table:
//!   pivot on the tag in the source (`reg --pivot client`) and group by
//!   `account`.
//! - **Order.** Groups in order of first appearance (the report's order,
//!   so by date for a register); rows keep their order within a group.
//! - **Subtotals.** Each group's subtotal sums its value columns. Running
//!   columns (`Total`, `Average`, `Balance`) don't add up and would jump
//!   about once the rows are regrouped, so a grouped table leaves them out.
//!   Earlier sections (an aging report's buckets) are replaced by the groups.
//! - **Refused.** A summary table (`balance` and the like), whose rows are
//!   already one per account, and a ledger, already one section per
//!   account; the caller shows the table as it is with the message.

use super::{Cell, DataTable, Mixed, Row, Section, TableKind};

/// The label of a group whose rows have no value for the field.
pub const NO_VALUE: &str = "(none)";

/// The value columns a grouped table drops: running totals.
const RUNNING: &[&str] = &["Total", "Average", "Balance"];

/// What a row is grouped by.
enum Key {
    Account,
    Payee,
    Description,
    Date,
    Month,
    Year,
    Code,
    Field(usize),
}

impl Key {
    fn of(&self, row: &Row) -> String {
        let detail = row.detail.as_ref();
        let date = || detail.map_or("", |d| d.date.as_str());
        match self {
            Self::Account => row.name.clone(),
            Self::Payee => detail
                .map(|d| {
                    d.description
                        .split('|')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string()
                })
                .unwrap_or_default(),
            Self::Description => detail.map(|d| d.description.clone()).unwrap_or_default(),
            Self::Date => date().to_string(),
            Self::Month => date().get(..7).unwrap_or("").to_string(),
            Self::Year => date().get(..4).unwrap_or("").to_string(),
            Self::Code => detail.map(|d| d.code.clone()).unwrap_or_default(),
            Self::Field(i) => row.fields.get(*i).cloned().unwrap_or_default(),
        }
    }
}

impl DataTable {
    /// The table grouped by `field` (see the [module docs](self)).
    ///
    /// # Errors
    /// A message for the author when the table isn't a detail report, is a
    /// ledger, or has no such field.
    pub fn grouped(&self, field: &str) -> Result<Self, String> {
        let wanted = field.trim().to_lowercase();
        if !self.kind.is_detail() {
            return Err(format!(
                "`group=` groups the rows of a detail report (register, aregister, print, open items); this {} table has a row per {}",
                self.kind.name(),
                self.row_header.to_lowercase()
            ));
        }
        if self.kind == TableKind::Ledger {
            return Err("a ledger is already grouped by account; `group=` is left out".to_string());
        }
        let key = match wanted.as_str() {
            "account" => Key::Account,
            "payee" => Key::Payee,
            "description" => Key::Description,
            "date" => Key::Date,
            "month" => Key::Month,
            "year" => Key::Year,
            "code" => Key::Code,
            w if w == self.row_header.to_lowercase() => Key::Account,
            w => match self.fields.iter().position(|f| f.to_lowercase() == w) {
                Some(i) => Key::Field(i),
                None => {
                    let fields: Vec<String> =
                        self.fields.iter().map(|f| f.to_lowercase()).collect();
                    return Err(format!(
                        "`group={}`: no such field; group by account, payee, description, date, month, year or code{}{} (for a tag, pivot on it in the source and group by account)",
                        field.trim(),
                        if fields.is_empty() { "" } else { ", or " },
                        fields.join(", ")
                    ));
                }
            },
        };

        let keep: Vec<usize> = (0..self.columns.len())
            .filter(|&i| !RUNNING.contains(&self.columns[i].label.as_str()))
            .collect();
        let cut = |row: &Row| Row {
            cells: keep.iter().map(|&i| row.cells[i].clone()).collect(),
            ..row.clone()
        };

        // Groups in order of first appearance.
        let mut groups: Vec<(String, Vec<&Row>)> = Vec::new();
        for row in &self.rows {
            let value = key.of(row);
            let value = if value.trim().is_empty() {
                NO_VALUE.to_string()
            } else {
                value
            };
            match groups.iter_mut().find(|(k, _)| *k == value) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((value, vec![row])),
            }
        }

        let mut rows = Vec::with_capacity(self.rows.len());
        let mut sections = Vec::with_capacity(groups.len());
        for (index, (title, members)) in groups.into_iter().enumerate() {
            let start = rows.len();
            rows.extend(members.iter().map(|r| Row {
                section: Some(index),
                ..cut(r)
            }));
            let cells = (0..keep.len())
                .map(|c| {
                    Cell::amount(Mixed::new(
                        rows[start..]
                            .iter()
                            .flat_map(|r| r.cells[c].value.quantities().iter().cloned()),
                    ))
                })
                .collect();
            sections.push(Section {
                title,
                rows: start..rows.len(),
                totals: Row {
                    name: "Total".to_string(),
                    label: "Total".to_string(),
                    depth: None,
                    section: Some(index),
                    detail: None,
                    // Blank text fields: a subtotal has no number or due date.
                    fields: if self.fields.is_empty() {
                        Vec::new()
                    } else {
                        vec![String::new(); self.fields.len()]
                    },
                    cells,
                    total: None,
                    average: None,
                },
                increases_total: true,
            });
        }
        Ok(Self {
            columns: keep.iter().map(|&i| self.columns[i].clone()).collect(),
            rows,
            sections,
            totals: self.totals.as_ref().map(cut),
            // The subtotals are what grouping is for (detail tables from
            // hledger never show totals); `totals=no` drops them.
            show: super::Show {
                grand_total: true,
                ..self.show
            },
            ..self.clone()
        })
    }
}
