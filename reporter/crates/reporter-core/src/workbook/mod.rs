//! A report as an Excel workbook, with charts Excel draws itself.
//!
//! A cover sheet (the title, the file, its journals, when), then one sheet per
//! block with a table. Reporter's app and command line, its iOS app and
//! Ledgeline's Custom tab all export through here ([`crate::show::Show::workbook`]).
//!
//! | Sheet | Holds |
//! | --- | --- |
//! | the table | the CSV's rows and columns ([`grid`]): amounts are numbers in the commodity's own format, dates are dates, all else is text |
//! | a chart per display Excel has one for | `Bar`, `Line`, `Pie` and `Top`, in the report's colours and order ([`charts`]) |
//! | the chart's figures | only when the table hasn't the values drawn as they are (rows folded into "(other)", signs flipped, a running total) |
//!
//! A chart shows one commodity, the one on screen, and never adds two
//! together. What it leaves out is said on the cover.
//!
//! # Text from a journal
//!
//! Payees, accounts and tags are only ever written as text
//! ([`cells::Pen::text`]), never through a call that reads a leading `=` as a
//! formula, and a text that starts like one is marked as text for Excel too,
//! so editing its cell doesn't turn it into one. Names inside a chart go
//! through [`names::literal`], since the chart writer takes `Food!A1` for a
//! reference.

mod cells;
mod charts;
mod grid;
mod names;
#[cfg(test)]
mod tests;

use rust_xlsxwriter::{DocProperties, Workbook, XlsxError};
use thiserror::Error;

use crate::DataTable;
use crate::render::SheetChart;
use cells::Pen;
pub use names::{attachment, file_name, slug};

/// The media type of an `.xlsx` file.
pub const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Why there is no workbook. Nothing in a report should cause one: it is the
/// writer refusing something this module let through.
#[derive(Debug, Error)]
#[error("the workbook couldn't be written: {0}")]
pub struct WorkbookError(#[from] XlsxError);

/// The first sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    /// The report's title (one block's, when only that is exported).
    pub title: String,
    /// The report's file.
    pub report: String,
    /// The journals it reads.
    pub journals: Vec<String>,
    /// When, `YYYY-MM-DD HH:MM` by the user's clock.
    pub exported: String,
    /// What else to say, each under its label: files read from outside the
    /// folder, a block that failed, what a chart leaves out.
    pub notes: Vec<(String, String)>,
}

/// One block's sheet.
#[derive(Debug, Clone)]
pub struct Sheet<'a> {
    /// The block's name for people.
    pub title: String,
    /// Its table.
    pub table: &'a DataTable,
    /// Its displays that Excel has a chart for.
    pub charts: Vec<SheetChart>,
}

/// The workbook, as an `.xlsx` file's bytes.
///
/// # Errors
/// [`WorkbookError`].
pub fn write(cover: &Cover, sheets: &[Sheet<'_>]) -> Result<Vec<u8>, WorkbookError> {
    let mut workbook = Workbook::new();
    let exported = cells::moment(&cover.exported);
    let mut properties = DocProperties::new().set_title(names::plain(&cover.title));
    if let Some(at) = &exported {
        properties = properties.set_creation_datetime(at);
    }
    workbook.set_properties(&properties);

    let titles = sheets.iter().map(|sheet| sheet.title.as_str());
    let names = names::sheet_names("Cover", titles);
    let mut notes = cover.notes.clone();
    let mut front = Pen::new(workbook.add_worksheet().set_name("Cover")?);
    front.width(0, 18)?;
    front.width(1, 80)?;
    front.title(0, 0, &cover.title)?;
    for sheet in sheets {
        for said in sheet.charts.iter().flat_map(|chart| &chart.said) {
            notes.push((sheet.title.clone(), said.clone()));
        }
    }
    front.strong(2, 0, "Report")?;
    front.text(2, 1, &cover.report)?;
    front.strong(3, 0, "Journals")?;
    front.text(3, 1, &cover.journals.join(", "))?;
    front.strong(4, 0, "Exported")?;
    match &exported {
        Some(at) => front.moment(4, 1, at)?,
        None => front.text(4, 1, &cover.exported)?,
    }
    for (row, (label, text)) in (5..).zip(&notes) {
        front.strong(row, 0, label)?;
        front.text(row, 1, text)?;
    }
    front.page()?;

    for (sheet, name) in sheets.iter().zip(&names) {
        let mut pen = Pen::new(workbook.add_worksheet().set_name(name)?);
        let grid = grid::Grid::of(sheet.table);
        grid.write(&mut pen)?;
        charts::write(&mut pen, name, &grid, sheet)?;
        pen.page()?;
    }
    Ok(workbook.save_to_buffer()?)
}
