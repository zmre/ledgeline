//! What a template sees: the block's [`DataTable`] in a shape made for
//! templates (numbers as numbers, every amount also as text in the
//! journal's style), the display's options and the theme's colours.
//!
//! ```text
//! table      { kind, title, row_header, commodity, columns, rows, sections, totals, show }
//! rows       = table.rows      columns = table.columns      totals = table.totals
//! row        { name, label, depth, section, date, description, code,
//!              cells: [cell], series: [number], total: cell, average: cell }
//! cell       { value: number, text, amounts: [{commodity, quantity}], goal: number|none, goal_text }
//! options    { key: "value", … }        (as written; `file` included)
//! theme      { chart: [14 colours], ink, muted, surface, track, good, warn, bad, info }
//! block      { id }
//! ```
//!
//! `value` is the amount in `table.commodity` (the display's `commodity=`,
//! else the table's default) as a float: for presentation only. The exact
//! amounts are `amounts[].quantity` strings. A row's `total` is hledger's
//! row total, else the sum of its cells.

use serde_json::{Map, Value, json};

use super::TemplateInput;
use crate::render::ThemeMode;
use crate::table::{Cell, DataTable, Mixed, Row};

/// The context for `input`, as JSON.
#[must_use]
pub fn context(input: &TemplateInput<'_>) -> Value {
    let table = input.table;
    let commodity = input
        .options
        .iter()
        .rev()
        .find(|o| o.key == "commodity")
        .map(|o| o.value.clone())
        .or_else(|| table.default_commodity().map(str::to_string))
        .unwrap_or_default();
    let shape = Shape {
        table,
        commodity: &commodity,
    };
    let rows: Vec<Value> = table.rows.iter().map(|r| shape.row(r)).collect();
    let columns: Vec<Value> = table
        .columns
        .iter()
        .map(|c| {
            json!({
                "label": c.label,
                "start": c.period.as_ref().and_then(|p| p.start.clone()),
                "end": c.period.as_ref().and_then(|p| p.end.clone()),
            })
        })
        .collect();
    let sections: Vec<Value> = table
        .sections
        .iter()
        .map(|s| {
            json!({
                "title": s.title,
                "rows": rows[s.rows.clone()].to_vec(),
                "totals": shape.row(&s.totals),
                "increases_total": s.increases_total,
            })
        })
        .collect();
    let totals = table.totals.as_ref().map(|t| shape.row(t));
    let options: Map<String, Value> = input
        .options
        .iter()
        .map(|o| (o.key.clone(), Value::String(o.value.clone())))
        .collect();
    let table_json = json!({
        "kind": table.kind.name(),
        "title": table.title,
        "row_header": table.row_header,
        "fields": table.fields,
        "commodity": commodity,
        "columns": columns,
        "rows": rows,
        "sections": sections,
        "totals": totals,
        "show": {
            "row_total": table.show.row_total,
            "row_average": table.show.row_average,
            "grand_total": table.show.grand_total,
        },
    });
    json!({
        "rows": table_json["rows"],
        "columns": table_json["columns"],
        "totals": table_json["totals"],
        "table": table_json,
        "options": options,
        "theme": theme(input.theme),
        "block": { "id": input.block_id },
    })
}

struct Shape<'a> {
    table: &'a DataTable,
    commodity: &'a str,
}

impl Shape<'_> {
    fn row(&self, row: &Row) -> Value {
        let cells: Vec<Value> = row.cells.iter().map(|c| self.cell(c)).collect();
        let series: Vec<Value> = row
            .cells
            .iter()
            .map(|c| number(&c.value, self.commodity))
            .collect();
        let summed;
        let total = match (&row.total, row.cells.as_slice()) {
            (Some(total), _) => Some(total),
            (None, [one]) => Some(one),
            (None, []) => None,
            // An amount and the running total after it: not to be added up.
            (None, [.., last]) if self.table.kind.is_detail() => Some(last),
            (None, cells) => {
                summed = Cell::amount(Mixed::new(
                    cells
                        .iter()
                        .flat_map(|c| c.value.quantities().iter().cloned()),
                ));
                Some(&summed)
            }
        }
        .map(|c| self.cell(c));
        let detail = row.detail.as_ref();
        json!({
            "name": row.name,
            "label": row.label,
            "depth": row.depth,
            "section": row.section,
            "date": detail.map(|d| d.date.clone()),
            "description": detail.map(|d| d.description.clone()),
            "code": detail.map(|d| d.code.clone()),
            "fields": row.fields,
            "cells": cells,
            "series": series,
            "total": total,
            "average": row.average.as_ref().map(|c| self.cell(c)),
        })
    }

    fn cell(&self, cell: &Cell) -> Value {
        let styles = &self.table.styles;
        json!({
            "value": number(&cell.value, self.commodity),
            "text": styles.format(&cell.value),
            "amounts": amounts(&cell.value),
            "goal": cell.goal.as_ref().map(|g| number(g, self.commodity)),
            "goal_text": cell.goal.as_ref().map(|g| styles.format(g)),
        })
    }
}

/// One commodity's amount as a JSON number (0 when absent).
fn number(amount: &Mixed, commodity: &str) -> Value {
    serde_json::Number::from_f64(amount.get(commodity).floating_point())
        .map_or(Value::from(0), Value::Number)
}

fn amounts(amount: &Mixed) -> Value {
    amount
        .quantities()
        .iter()
        .map(|q| {
            json!({
                "commodity": q.commodity,
                "quantity": ledgeline_core::view::wire::plain_decimal(q.value),
            })
        })
        .collect()
}

/// The theme's colours: CSS variables with the default-light fallback in
/// the app (a theme switch recolours the block), plain default-light
/// colours in a snapshot.
fn theme(mode: ThemeMode) -> Value {
    let token = |name: &str| crate::render::theme::token_value(name, mode);
    let chart: Vec<Value> = (1..=crate::render::theme::SLOTS)
        .map(|n| Value::String(token(&format!("c{n}"))))
        .collect();
    json!({
        "chart": chart,
        "ink": token("tx"),
        "muted": token("tm"),
        "surface": token("sf"),
        "track": token("tr"),
        "good": token("good"),
        "warn": token("warn"),
        "bad": token("bad"),
        "info": token("info"),
    })
}
