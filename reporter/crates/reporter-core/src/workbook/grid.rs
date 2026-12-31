//! A block's table as a sheet: the same rows, columns and names as its CSV.
//!
//! The header is row 1. A period's heading is its first day, shown as the
//! table names it (`2026-03`), and a day in a column of days is a date. A
//! budget's cell, which reads "$451.90 [113% of $400.00]" on screen, is two
//! columns here, so that both are numbers.

use ledgeline_core::Dec;
use ledgeline_core::display::{MAX_QUANTITY_DECIMALS, display_places};
use rust_xlsxwriter::XlsxError;

use super::cells::{Look, Pen};
use crate::DataTable;
use crate::TableKind;
use crate::render::dates::Day;
use crate::table::{Mixed, Quantity, Styles, number_format, plain_style};

/// What one cell holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cell {
    Blank,
    Text(String),
    /// Amounts in several commodities: their text, where a number would be.
    Several(String),
    Day(Day),
    Amount(Quantity),
}

/// One column's heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Heading {
    pub text: String,
    /// The first day of its period and the format that shows it as `text`.
    pub day: Option<(Day, &'static str)>,
}

#[derive(Debug)]
pub(super) struct GridRow {
    pub cells: Vec<Cell>,
    pub strong: bool,
    pub depth: u32,
    /// The name a chart knows the row by.
    pub series: String,
}

/// A table laid out on a sheet: the header on row 0, `rows[i]` on row `i + 1`.
#[derive(Debug)]
pub(super) struct Grid {
    pub header: Vec<Heading>,
    /// How many leading columns are text.
    pub text_columns: usize,
    /// Whether its rows are postings or transactions, dated in column A.
    pub detail: bool,
    /// Whether each period has one column (a budget's have two).
    pub one_per_period: bool,
    pub rows: Vec<GridRow>,
    /// Column widths, in characters.
    pub widths: Vec<u16>,
    formats: Styles,
}

/// The number format a whole ISO day has.
pub(super) const DAY: &str = "yyyy-mm-dd";
/// The format that shows a month's first day as hledger names the month.
pub(super) const MONTH: &str = "yyyy-mm";
/// The format that shows a year's first day as the year.
pub(super) const YEAR: &str = "yyyy";

impl Grid {
    pub(super) fn of(table: &DataTable) -> Self {
        let text = table.text_grid(false);
        let budget = table.kind == TableKind::Budget;
        let text_columns = text.text_columns;
        let periods = table.columns.iter().map(|c| c.period.as_ref());
        let days = std::iter::repeat_n(None, text_columns)
            .chain(periods.map(|p| p.and_then(|p| Day::parse(p.start.as_deref()?))))
            .chain(std::iter::repeat(None));
        let header: Vec<Heading> = text
            .header
            .iter()
            .zip(days)
            .enumerate()
            .flat_map(|(i, (label, day))| {
                let goal = (budget && i >= text_columns).then(|| Heading {
                    text: format!("{label} goal"),
                    day: None,
                });
                let heading = Heading {
                    text: label.clone(),
                    day: day.and_then(|day| Some((day, period_format(day, label)?))),
                };
                std::iter::once(heading).chain(goal)
            })
            .collect();
        let mut rows: Vec<GridRow> = text
            .rows
            .iter()
            .map(|row| GridRow {
                cells: row
                    .cells
                    .iter()
                    .zip(&row.values)
                    .enumerate()
                    .flat_map(|(i, (label, value))| {
                        let shown = match value {
                            Some(cell) => amount(&cell.value, &table.styles),
                            None if label.is_empty() => Cell::Blank,
                            None => Cell::Text(label.clone()),
                        };
                        let goal = (budget && i >= text_columns).then(|| {
                            value
                                .and_then(|cell| cell.goal.as_ref())
                                .map_or(Cell::Blank, |goal| amount(goal, &table.styles))
                        });
                        std::iter::once(shown).chain(goal)
                    })
                    .collect(),
                strong: row.strong,
                depth: row.depth.unwrap_or(0),
                series: row.series.to_string(),
            })
            .collect();
        blank_unsummed(&mut rows);
        date_columns(&mut rows, text_columns, table.kind.is_detail());
        let mut grid = Self {
            header,
            text_columns,
            detail: table.kind.is_detail(),
            one_per_period: !budget,
            rows,
            widths: Vec::new(),
            formats: table.styles.clone(),
        };
        grid.widths = grid.fitted();
        grid
    }

    /// Row `index`'s place on the sheet.
    pub(super) fn sheet_row(index: usize) -> u32 {
        u32::try_from(index + 1).unwrap_or(u32::MAX)
    }

    pub(super) fn write(&self, pen: &mut Pen<'_>) -> Result<(), XlsxError> {
        for (col, width) in (0..).zip(&self.widths) {
            pen.width(col, *width)?;
        }
        for (i, (col, heading)) in (0..).zip(&self.header).enumerate() {
            let look = Look {
                header: true,
                right: i >= self.text_columns,
                ..Look::default()
            };
            match heading.day {
                Some((day, format)) => pen.day(0, col, day, format, look)?,
                None => pen.styled(0, col, &heading.text, look)?,
            }
        }
        for (index, row) in self.rows.iter().enumerate() {
            let at = Self::sheet_row(index);
            for (col, cell) in (0..).zip(&row.cells) {
                let look = Look {
                    strong: row.strong,
                    indent: if col == 0 {
                        u8::try_from(row.depth).unwrap_or(u8::MAX)
                    } else {
                        0
                    },
                    ..Look::default()
                };
                match cell {
                    Cell::Blank => {}
                    Cell::Text(text) => pen.styled(at, col, text, look)?,
                    Cell::Several(text) => {
                        pen.styled(
                            at,
                            col,
                            text,
                            Look {
                                right: true,
                                ..look
                            },
                        )?;
                    }
                    Cell::Day(day) => pen.day(at, col, *day, DAY, look)?,
                    Cell::Amount(q) => {
                        pen.amount(at, col, q.value, &quantity_format(q, &self.formats), look)?;
                    }
                }
            }
        }
        pen.header_stays()
    }

    /// Wide enough for what each column holds, and no wider: a year of months
    /// has to fit across a printed page.
    fn fitted(&self) -> Vec<u16> {
        let detail = self.detail;
        (0..self.header.len())
            .map(|col| {
                let texts = self
                    .rows
                    .iter()
                    .filter(|r| !r.strong || col > 0)
                    .map(|row| {
                        let indent = if col == 0 { row.depth as usize * 2 } else { 0 };
                        indent
                            + match row.cells.get(col) {
                                Some(Cell::Text(t) | Cell::Several(t)) => t.chars().count(),
                                Some(Cell::Amount(q)) => {
                                    self.formats.format_quantity(q).chars().count()
                                }
                                Some(Cell::Day(_)) => DAY.len(),
                                Some(Cell::Blank) | None => 0,
                            }
                    });
                let longest = texts
                    .chain([self.header[col].text.chars().count()])
                    .max()
                    .unwrap_or(0)
                    + 2;
                let (least, most) = match (col, detail) {
                    // Dates.
                    (0, true) => (12, 40),
                    // Names: accounts, descriptions.
                    (0, false) => (20, 70),
                    (1 | 2, true) => (20, 60),
                    _ => (12, 60),
                };
                u16::try_from(longest.clamp(least, most)).unwrap_or(16)
            })
            .collect()
    }
}

/// The format that shows `day`, a period's first, as its heading `label`;
/// `None` for a label no date format writes (`2026Q1`).
fn period_format(day: Day, label: &str) -> Option<&'static str> {
    let iso = day.iso();
    match label.len() {
        10 if iso == label => Some(DAY),
        7 if iso[..7] == *label => Some(MONTH),
        4 if iso[..4] == *label => Some(YEAR),
        _ => None,
    }
    // Excel's calendar starts in 1900; a heading before it stays text.
    .filter(|_| super::cells::excel_day(day).is_some())
}

fn amount(value: &Mixed, styles: &Styles) -> Cell {
    match value.quantities() {
        [] => Cell::Amount(Quantity {
            commodity: String::new(),
            value: Dec::zero(),
        }),
        [one] => Cell::Amount(one.clone()),
        _ => Cell::Several(styles.format(value)),
    }
}

/// The number format of one amount: its commodity's side, spacing and
/// decimals, more of them when those would show a small amount as zero.
pub(super) fn quantity_format(q: &Quantity, styles: &Styles) -> String {
    let fallback;
    let style = match styles.get(&q.commodity) {
        Some(style) => style,
        None => {
            fallback = plain_style(&q.commodity, q.value.places);
            &fallback
        }
    };
    number_format(
        &q.commodity,
        style.side,
        style.spaced,
        display_places(q.value, style.precision, MAX_QUANTITY_DECIMALS),
    )
}

/// Blank the totals of columns that aren't added up (a subscription's typical
/// charge): the table has nothing there, which reads as 0. A column of
/// amounts that are all above zero, or all below it, can't add up to nothing.
fn blank_unsummed(rows: &mut [GridRow]) {
    let width = rows.iter().map(|row| row.cells.len()).max().unwrap_or(0);
    for col in 0..width {
        let values = || {
            rows.iter()
                .filter(|row| !row.strong)
                .filter_map(move |row| match row.cells.get(col) {
                    Some(Cell::Amount(q)) => Some(q.value),
                    _ => None,
                })
        };
        let some = values().any(|v| !v.is_zero());
        let one_sign = values().all(|v| !v.mantissa.is_negative())
            || values().all(|v| v.is_zero() || v.mantissa.is_negative());
        if !(some && one_sign) {
            continue;
        }
        for row in rows.iter_mut().filter(|row| row.strong) {
            if let Some(cell @ Cell::Amount(_)) = row.cells.get_mut(col)
                && matches!(cell, Cell::Amount(q) if q.value.is_zero() && q.commodity.is_empty())
            {
                *cell = Cell::Blank;
            }
        }
    }
}

/// Make dates of a detail table's first column, and of any other text column
/// holding only days (a due date).
fn date_columns(rows: &mut [GridRow], text_columns: usize, detail: bool) {
    let day_in = |cell: &Cell| match cell {
        Cell::Text(text) if text.len() == 10 => Day::parse(text),
        _ => None,
    };
    let columns: Vec<usize> = (0..text_columns)
        .filter(|&col| {
            // A report's own names are names, even if they are all days.
            (detail && col == 0)
                || (col > if detail { 2 } else { 0 } && {
                    let mut filled = rows
                        .iter()
                        .filter_map(|row| row.cells.get(col))
                        .filter(|cell| **cell != Cell::Blank)
                        .peekable();
                    filled.peek().is_some() && filled.all(|cell| day_in(cell).is_some())
                })
        })
        .collect();
    for row in rows.iter_mut().filter(|row| !row.strong) {
        for &col in &columns {
            if let Some(cell) = row.cells.get_mut(col)
                && let Some(day) = day_in(cell)
            {
                *cell = Cell::Day(day);
            }
        }
    }
}
