//! Writing a [`DataTable`] out: amounts in the journal's commodity styles,
//! and the table as markdown (snapshots, `query -O md`), CSV and JSON.
//!
//! Markdown and CSV share one text grid ([`DataTable::text_grid`]), so the
//! two never disagree about which columns a table has.

use ledgeline_core::display::{MAX_QUANTITY_DECIMALS, format_amount};
use ledgeline_core::model::{AmountStyle, CommoditySide};
use ledgeline_core::view::wire::plain_decimal;
use serde_json::{Value, json};

use super::{Cell, DataTable, Mixed, Quantity, Row, Styles};

/// Two no-break spaces per tree level: markdown keeps them, where it would
/// collapse ordinary spaces.
const INDENT: &str = "\u{a0}\u{a0}";

impl Styles {
    /// One quantity as the journal writes it (`$1,234.56`, `3.1 mi`, `12`).
    /// Precision is the commodity's display precision, capped at
    /// [`MAX_QUANTITY_DECIMALS`] and never rounding a non-zero value to zero.
    #[must_use]
    pub fn format_quantity(&self, quantity: &Quantity) -> String {
        let fallback;
        let style = match self.get(&quantity.commodity) {
            Some(style) => style,
            None => {
                fallback = plain_style(&quantity.commodity, quantity.value.places);
                &fallback
            }
        };
        format_amount(
            &quantity.commodity,
            quantity.value,
            style,
            MAX_QUANTITY_DECIMALS,
        )
    }

    /// A mixed amount, commodities joined with `, `; `0` when empty.
    #[must_use]
    pub fn format(&self, amount: &Mixed) -> String {
        if amount.quantities().is_empty() {
            return "0".to_string();
        }
        amount
            .quantities()
            .iter()
            .map(|q| self.format_quantity(q))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A cell: its amount, and the goal in hledger's budget form when it has
    /// one: `$451.90 [113% of $400.00]` (Patrick, 2026-12-07). The percentage
    /// appears only when actual and goal are one and the same commodity and
    /// the goal isn't zero; otherwise `$451.90 [$400.00, 5 mi]`.
    #[must_use]
    pub fn format_cell(&self, cell: &Cell) -> String {
        let actual = self.format(&cell.value);
        match &cell.goal {
            Some(goal) => match budget_percent(&cell.value, goal) {
                Some(pct) => format!("{actual} [{pct}% of {}]", self.format(goal)),
                None => format!("{actual} [{}]", self.format(goal)),
            },
            None => actual,
        }
    }
}

/// `actual ÷ goal × 100`, rounded to a whole percent, computed exactly. `None`
/// unless the goal is one non-zero quantity and the actual is empty or that
/// same commodity.
fn budget_percent(actual: &Mixed, goal: &Mixed) -> Option<String> {
    let [goal] = goal.quantities() else {
        return None;
    };
    if goal.value.is_zero() {
        return None;
    }
    let actual = match actual.quantities() {
        [] => ledgeline_core::decimal::Dec::zero(),
        [one] if one.commodity == goal.commodity => one.value,
        _ => return None,
    };
    let (ratio, _) = actual.div(goal.value, 6).ok()?;
    let pct = ratio
        .mul(ledgeline_core::decimal::Dec::new(100, 0))
        .ok()?
        .rounded(0)
        .ok()?;
    Some(plain_decimal(pct))
}

/// The style for a commodity hledger reported none for: a one-character
/// symbol on the left (`$5`), anything else on the right after a space
/// (`5 mi`), at the value's own precision.
pub(crate) fn plain_style(commodity: &str, places: u32) -> AmountStyle {
    let symbol = commodity.chars().count() == 1 && !commodity.chars().all(char::is_alphanumeric);
    AmountStyle {
        side: if symbol {
            CommoditySide::Left
        } else {
            CommoditySide::Right
        },
        spaced: !symbol,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: places,
    }
}

/// A table as rows of text, for markdown and CSV.
pub(crate) struct TextGrid<'t> {
    pub(crate) header: Vec<String>,
    /// How many leading columns are text (left-aligned); the rest are amounts.
    pub(crate) text_columns: usize,
    pub(crate) rows: Vec<TextRow<'t>>,
}

pub(crate) struct TextRow<'t> {
    pub(crate) cells: Vec<String>,
    /// Beside `cells`, the table's cell each amount is written from; `None`
    /// under a text column and in a heading.
    pub(crate) values: Vec<Option<&'t Cell>>,
    /// A heading or totals row.
    pub(crate) strong: bool,
    /// The row's tree depth (balance reports).
    pub(crate) depth: Option<u32>,
    /// The name a chart knows this row by: its own, and for a section's
    /// totals the section's.
    pub(crate) series: &'t str,
}

/// A cell's one exact quantity, when it shows a single commodity and no goal.
pub(crate) fn lone_quantity(cell: &Cell) -> Option<Quantity> {
    if cell.goal.is_some() {
        return None;
    }
    match cell.value.quantities() {
        [one] => Some(one.clone()),
        [] => Some(Quantity {
            commodity: String::new(),
            value: ledgeline_core::decimal::Dec::zero(),
        }),
        _ => None,
    }
}

impl DataTable {
    /// The table as a GitHub-flavoured markdown table, amounts in the
    /// journal's styles, tree rows indented, section and totals rows bold.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let grid = self.text_grid(true);
        let line = |cells: &[String]| format!("| {} |\n", cells.join(" | "));
        let rule: Vec<String> = (0..grid.header.len())
            .map(|i| {
                if i < grid.text_columns {
                    "---".to_string()
                } else {
                    "---:".to_string()
                }
            })
            .collect();
        let header: Vec<String> = grid.header.iter().map(|h| escape_md(h)).collect();
        let body = grid.rows.iter().map(|row| {
            let cells: Vec<String> = row
                .cells
                .iter()
                .enumerate()
                .map(|(i, text)| {
                    let text = escape_md(text);
                    if row.strong && i == 0 && !text.trim().is_empty() {
                        format!("**{text}**")
                    } else {
                        text
                    }
                })
                .collect();
            line(&cells)
        });
        std::iter::once(line(&header))
            .chain(std::iter::once(line(&rule)))
            .chain(body)
            .collect()
    }

    /// The table as an HTML `<table class="lr-table">`: the markdown table's
    /// cells, every text escaped, amounts right-aligned (`class="num"`),
    /// totals and section rows bold. `totals=false` drops the totals and
    /// section-totals rows; `transpose` swaps rows and columns.
    #[must_use]
    pub fn to_html(&self, totals: bool, transpose: bool) -> String {
        let grid = self.text_grid(true);
        let mut header = grid.header.clone();
        let mut rows: Vec<(Vec<String>, bool)> = grid
            .rows
            .into_iter()
            .filter(|r| totals || !r.strong || r.cells.iter().skip(1).all(String::is_empty))
            .map(|r| (r.cells, r.strong))
            .collect();
        let mut text_columns = grid.text_columns;
        if transpose {
            let width = header.len();
            let all: Vec<Vec<String>> = std::iter::once(header.clone())
                .chain(rows.iter().map(|(cells, _)| cells.clone()))
                .collect();
            let flipped: Vec<Vec<String>> = (0..width)
                .map(|i| {
                    all.iter()
                        .map(|row| row.get(i).cloned().unwrap_or_default())
                        .collect()
                })
                .collect();
            header = flipped.first().cloned().unwrap_or_default();
            rows = flipped
                .into_iter()
                .skip(1)
                .map(|cells| (cells, false))
                .collect();
            text_columns = 1;
        }
        let mut html = String::from("<table class=\"lr-table\"><thead><tr>");
        for (i, h) in header.iter().enumerate() {
            let class = if i < text_columns {
                ""
            } else {
                " class=\"num\""
            };
            html.push_str(&format!("<th{class}>{}</th>", escape_html(h)));
        }
        html.push_str("</tr></thead><tbody>");
        for (cells, strong) in &rows {
            html.push_str(if *strong {
                "<tr class=\"strong\">"
            } else {
                "<tr>"
            });
            for (i, cell) in cells.iter().enumerate() {
                let class = if i < text_columns {
                    ""
                } else {
                    " class=\"num\""
                };
                html.push_str(&format!("<td{class}>{}</td>", escape_html(cell)));
            }
            html.push_str("</tr>");
        }
        html.push_str("</tbody></table>");
        html
    }

    /// The table as CSV (RFC 4180 quoting, `\n` line ends), amounts in the
    /// journal's styles, full account names.
    #[must_use]
    pub fn to_csv(&self) -> String {
        let grid = self.text_grid(false);
        std::iter::once(&grid.header)
            .chain(grid.rows.iter().map(|r| &r.cells))
            .map(|cells| {
                let mut line = cells
                    .iter()
                    .map(|c| csv_field(c))
                    .collect::<Vec<_>>()
                    .join(",");
                line.push('\n');
                line
            })
            .collect()
    }

    /// The table as a spreadsheet grid (the app's Excel export): the CSV's
    /// header and rows (full account names), each cell's text in the
    /// journal's style and, when it shows one quantity and no goal, that
    /// quantity exactly (`quantity` as a plain decimal string, `commodity`,
    /// and `precision`, the commodity's display places). Rows carry `strong`
    /// (headings, totals) and their tree `depth`.
    #[must_use]
    pub fn to_grid_json(&self) -> Value {
        let grid = self.text_grid(false);
        let rows: Vec<Value> = grid
            .rows
            .iter()
            .map(|row| {
                let cells: Vec<Value> = row
                    .cells
                    .iter()
                    .zip(&row.values)
                    .map(|(text, cell)| match cell.and_then(lone_quantity) {
                        Some(q) => json!({
                            "text": text,
                            "quantity": plain_decimal(q.value),
                            "commodity": q.commodity,
                            "precision": self
                                .styles
                                .get(&q.commodity)
                                .map_or(q.value.places, |s| s.precision)
                                .min(MAX_QUANTITY_DECIMALS),
                        }),
                        None => json!({ "text": text }),
                    })
                    .collect();
                json!({ "cells": cells, "strong": row.strong, "depth": row.depth })
            })
            .collect();
        json!({ "header": grid.header, "rows": rows })
    }

    /// The table as JSON, amounts exact (`"quantity": "1234.50"` strings),
    /// with the styles to show them.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind.name(),
            "title": self.title,
            "rowHeader": self.row_header,
            "fields": self.fields,
            "columns": self.columns.iter().map(|c| json!({
                "label": c.label,
                "start": c.period.as_ref().and_then(|p| p.start.clone()),
                "end": c.period.as_ref().and_then(|p| p.end.clone()),
            })).collect::<Vec<_>>(),
            "rows": self.rows.iter().map(row_json).collect::<Vec<_>>(),
            "sections": self.sections.iter().map(|s| json!({
                "title": s.title,
                "rows": [s.rows.start, s.rows.end],
                "totals": row_json(&s.totals),
                "increasesTotal": s.increases_total,
            })).collect::<Vec<_>>(),
            "totals": self.totals.as_ref().map(row_json),
            "show": {
                "rowTotal": self.show.row_total,
                "rowAverage": self.show.row_average,
                "grandTotal": self.show.grand_total,
            },
            "styles": self.styles.iter().map(|(commodity, style)| (commodity.to_string(), json!({
                "side": match style.side { CommoditySide::Left => "left", CommoditySide::Right => "right" },
                "spaced": style.spaced,
                "decimalMark": style.decimal_mark.map(String::from),
                "digitGroups": style.digit_groups.as_deref().map(|g| json!({
                    "mark": g.mark.to_string(),
                    "sizes": g.sizes,
                })),
                "precision": style.precision,
            }))).collect::<serde_json::Map<_, _>>(),
        })
    }

    /// The text grid. `display` indents tree rows by their short labels (for
    /// markdown); otherwise rows show their full names (for CSV).
    pub(crate) fn text_grid<'t>(&'t self, display: bool) -> TextGrid<'t> {
        let value_header = self.columns.iter().map(|c| c.label.clone());
        if self.kind.is_detail() {
            return self.detail_grid(value_header.collect());
        }
        let header = std::iter::once(self.row_header.clone())
            .chain(self.fields.iter().cloned())
            .chain(value_header)
            .chain(self.show.row_total.then(|| "Total".to_string()))
            .chain(self.show.row_average.then(|| "Average".to_string()))
            .collect();
        let row_text = |row: &Row| -> String {
            match (display, row.depth) {
                (true, Some(depth)) => format!(
                    "{}{}",
                    INDENT.repeat(usize::try_from(depth).unwrap_or(0)),
                    row.label
                ),
                (true, None) => row.label.clone(),
                (false, _) => row.name.clone(),
            }
        };
        let values = |row: &'t Row, name: String, strong: bool, series: &'t str| TextRow {
            values: std::iter::repeat_n(None, 1 + self.fields.len())
                .chain(row.cells.iter().map(Some))
                .chain(self.show.row_total.then_some(row.total.as_ref()))
                .chain(self.show.row_average.then_some(row.average.as_ref()))
                .collect(),
            depth: row.depth,
            series,
            cells: std::iter::once(Some(name))
                .chain(self.field_texts(row).map(Some))
                .chain(row.cells.iter().map(|c| Some(self.styles.format_cell(c))))
                .chain(
                    self.show
                        .row_total
                        .then(|| row.total.as_ref().map(|c| self.styles.format_cell(c))),
                )
                .chain(
                    self.show
                        .row_average
                        .then(|| row.average.as_ref().map(|c| self.styles.format_cell(c))),
                )
                .map(|cell| cell.unwrap_or_default())
                .collect(),
            strong,
        };
        let width = 1
            + self.fields.len()
            + self.columns.len()
            + usize::from(self.show.row_total)
            + usize::from(self.show.row_average);
        let mut rows: Vec<TextRow<'_>> = Vec::new();
        if self.sections.is_empty() {
            rows.extend(
                self.rows
                    .iter()
                    .map(|r| values(r, row_text(r), false, &r.name)),
            );
        } else {
            for section in &self.sections {
                rows.push(heading(&section.title, width));
                rows.extend(
                    self.rows[section.rows.clone()]
                        .iter()
                        .map(|r| values(r, row_text(r), false, &r.name)),
                );
                if self.show.grand_total {
                    rows.push(values(
                        &section.totals,
                        section.totals.label.clone(),
                        true,
                        &section.title,
                    ));
                }
            }
        }
        if let Some(totals) = self.totals.as_ref().filter(|_| self.show.grand_total) {
            rows.push(values(totals, totals.label.clone(), true, &totals.name));
        }
        TextGrid {
            header,
            text_columns: 1 + self.fields.len(),
            rows,
        }
    }

    /// A row's text fields, one per [`DataTable::fields`] name (blank where
    /// the row has none).
    fn field_texts<'r>(&'r self, row: &'r Row) -> impl Iterator<Item = String> + 'r {
        (0..self.fields.len()).map(|i| row.fields.get(i).cloned().unwrap_or_default())
    }

    /// Detail tables: date and description on each transaction's first row
    /// (and on the first row of each section); a row with no transaction
    /// (a ledger's opening balance) shows its label as the description.
    /// Sections get a heading and, unless `-N`, a totals row; the grand
    /// totals come last.
    fn detail_grid<'t>(&'t self, value_header: Vec<String>) -> TextGrid<'t> {
        let header = ["Date", "Description", self.row_header.as_str()]
            .into_iter()
            .map(str::to_string)
            .chain(self.fields.iter().cloned())
            .chain(value_header)
            .collect();
        let width = 3 + self.fields.len() + self.columns.len();
        let body = |rows: &'t [Row]| -> Vec<TextRow<'t>> {
            rows.iter()
                .enumerate()
                .map(|(index, row)| {
                    let transaction = |r: &Row| r.detail.as_ref().map(|d| d.transaction);
                    let first = index == 0 || transaction(row) != transaction(&rows[index - 1]);
                    let (date, description, label) = match (&row.detail, first) {
                        (Some(detail), true) => (
                            detail.date.clone(),
                            detail.description.clone(),
                            row.label.clone(),
                        ),
                        (Some(_), false) => (String::new(), String::new(), row.label.clone()),
                        (None, _) => (String::new(), row.label.clone(), String::new()),
                    };
                    TextRow {
                        cells: [date, description, label]
                            .into_iter()
                            .chain(self.field_texts(row))
                            .chain(row.cells.iter().map(|c| self.styles.format_cell(c)))
                            .collect(),
                        values: std::iter::repeat_n(None, 3 + self.fields.len())
                            .chain(row.cells.iter().map(Some))
                            .collect(),
                        strong: false,
                        depth: None,
                        series: &row.name,
                    }
                })
                .collect()
        };
        let totals = |row: &'t Row| TextRow {
            cells: std::iter::once(row.label.clone())
                .chain(std::iter::repeat_n(String::new(), 2))
                .chain(self.field_texts(row))
                .chain(row.cells.iter().map(|c| self.styles.format_cell(c)))
                .collect(),
            values: std::iter::repeat_n(None, 3 + self.fields.len())
                .chain(row.cells.iter().map(Some))
                .collect(),
            strong: true,
            depth: None,
            series: &row.name,
        };
        let mut rows: Vec<TextRow<'_>> = Vec::new();
        if self.sections.is_empty() {
            rows.extend(body(&self.rows));
        } else {
            for section in &self.sections {
                rows.push(heading(&section.title, width));
                rows.extend(body(&self.rows[section.rows.clone()]));
                if self.show.grand_total {
                    rows.push(totals(&section.totals));
                }
            }
        }
        if let Some(grand) = self.totals.as_ref().filter(|_| self.show.grand_total) {
            rows.push(totals(grand));
        }
        TextGrid {
            header,
            text_columns: 3 + self.fields.len(),
            rows,
        }
    }
}

/// A section's heading row: its title, the rest blank.
fn heading(title: &str, width: usize) -> TextRow<'_> {
    let mut cells = vec![String::new(); width];
    cells[0] = title.to_string();
    TextRow {
        values: vec![None; cells.len()],
        cells,
        strong: true,
        depth: None,
        series: "",
    }
}

fn row_json(row: &Row) -> Value {
    json!({
        "name": row.name,
        "label": row.label,
        "depth": row.depth,
        "section": row.section,
        "fields": row.fields,
        "detail": row.detail.as_ref().map(|d| json!({
            "date": d.date,
            "description": d.description,
            "code": d.code,
            "transaction": d.transaction,
        })),
        "cells": row.cells.iter().map(cell_json).collect::<Vec<_>>(),
        "total": row.total.as_ref().map(cell_json),
        "average": row.average.as_ref().map(cell_json),
    })
}

fn cell_json(cell: &Cell) -> Value {
    json!({
        "value": mixed_json(&cell.value),
        "goal": cell.goal.as_ref().map(mixed_json),
    })
}

fn mixed_json(amount: &Mixed) -> Value {
    amount
        .quantities()
        .iter()
        .map(|q| json!({"commodity": q.commodity, "quantity": plain_decimal(q.value)}))
        .collect()
}

/// A markdown table cell: the punctuation that would start inline markup
/// (or raw HTML) backslash-escaped, pipes too, line breaks flattened. Account
/// names and descriptions come from the journal, so a snapshot must show them
/// as text.
fn escape_md(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '\\' | '|' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                '\r' | '\n' => out.push(' '),
                _ => out.push(c),
            }
            out
        })
}

/// Text for HTML: markup characters escaped, `(` and `=` encoded so no
/// account name can read as `url(` or an `on…=` attribute.
fn escape_html(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                '(' => out.push_str("&#40;"),
                '=' => out.push_str("&#61;"),
                c if c.is_control() => out.push(' '),
                c => out.push(c),
            }
            out
        })
}

/// One CSV field, quoted when it has to be, and kept from being read as a
/// spreadsheet formula ([`csv_text`]).
pub(super) fn csv_field(text: &str) -> String {
    let text = csv_text(text);
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into_owned()
    }
}

/// `text` with a `'` in front when a spreadsheet would read it as a formula
/// (security finding 14): it starts with `=`, `+`, `-`, `@`, a tab or a
/// carriage return, as an account name, payee or tag value from a journal
/// can. A plain number (`-12.50`, `+3`, `-1,234.50`: a sign, then only
/// digits and `.`/`,`/space grouping) is left alone, so negative amounts
/// without a commodity stay numbers.
fn csv_text(text: &str) -> std::borrow::Cow<'_, str> {
    let risky = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    if risky && !is_plain_number(text) {
        std::borrow::Cow::Owned(format!("'{text}"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// A sign, a digit, then only digits and grouping (`.`, `,`, spaces).
fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}'))
}

#[cfg(test)]
mod budget_percent_tests {
    use super::*;
    use ledgeline_core::Dec;

    fn m(pairs: &[(&str, i128, u32)]) -> Mixed {
        Mixed::new(pairs.iter().map(|&(c, v, p)| Quantity {
            commodity: c.to_string(),
            value: Dec::new(v, p),
        }))
    }

    #[test]
    fn whole_percent_of_one_commodity() {
        assert_eq!(
            budget_percent(&m(&[("$", 45_190, 2)]), &m(&[("$", 40_000, 2)])).as_deref(),
            Some("113")
        );
        assert_eq!(
            budget_percent(&m(&[]), &m(&[("$", 300, 0)])).as_deref(),
            Some("0")
        );
        assert_eq!(
            budget_percent(&m(&[("mi", -5, 0)]), &m(&[("mi", 20, 0)])).as_deref(),
            Some("-25")
        );
    }

    #[test]
    fn no_percent_when_it_would_mislead() {
        assert_eq!(budget_percent(&m(&[("$", 5, 0)]), &m(&[("$", 0, 0)])), None);
        assert_eq!(
            budget_percent(&m(&[("mi", 5, 0)]), &m(&[("$", 10, 0)])),
            None
        );
        assert_eq!(
            budget_percent(&m(&[("$", 5, 0)]), &m(&[("$", 10, 0), ("mi", 2, 0)])),
            None
        );
    }
}
