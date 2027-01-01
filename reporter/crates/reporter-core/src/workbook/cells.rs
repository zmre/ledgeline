//! Writing one cell: every way a value reaches a sheet.

use ledgeline_core::Dec;
use ledgeline_core::view::wire::plain_decimal;
use rust_xlsxwriter::{ExcelDateTime, Format, FormatAlign, Worksheet, XlsxError};

use super::names::{clip, plain};
use crate::render::dates::Day;

/// The header row's fill (Ledgeline's reports use it too).
const HEADER_FILL: &str = "#1E293B";
/// The most text a cell takes, in UTF-16 units.
const MAX_TEXT: usize = 32_767;

/// How a cell looks beside what it holds.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Look {
    /// The header row's colours.
    pub header: bool,
    /// Bold: a heading or a total.
    pub strong: bool,
    /// Right-aligned text (numbers are anyway).
    pub right: bool,
    /// Levels of indent.
    pub indent: u8,
}

impl Look {
    fn format(self) -> Format {
        let mut format = Format::new();
        if self.header {
            format = format
                .set_bold()
                .set_font_color("#FFFFFF")
                .set_background_color(HEADER_FILL);
        }
        if self.strong {
            format = format.set_bold();
        }
        if self.right {
            format = format.set_align(FormatAlign::Right);
        }
        if self.indent > 0 {
            // Excel's own limit is 15.
            format = format.set_indent(self.indent.min(15));
        }
        format
    }
}

/// A day as Excel counts them; `None` before 1900, where it doesn't.
pub(super) fn excel_day(day: Day) -> Option<ExcelDateTime> {
    let (year, month, day) = day.ymd();
    ExcelDateTime::from_ymd(
        u16::try_from(year).ok().filter(|y| *y >= 1900)?,
        u8::try_from(month).ok()?,
        u8::try_from(day).ok()?,
    )
    .ok()
}

/// `YYYY-MM-DD HH:MM` as a date and time.
pub(super) fn moment(text: &str) -> Option<ExcelDateTime> {
    let (date, time) = text.split_once(' ')?;
    let mut parts = time.split(':');
    let hour = parts.next()?.parse().ok()?;
    let minute = parts.next()?.parse().ok()?;
    excel_day(Day::parse(date)?)?.and_hms(hour, minute, 0).ok()
}

/// A value as a cell's number: the double nearest it.
pub(super) fn number(value: Dec) -> f64 {
    plain_decimal(value)
        .parse()
        .unwrap_or_else(|_| value.floating_point())
}

/// Writes one sheet.
pub(super) struct Pen<'s> {
    sheet: &'s mut Worksheet,
}

impl<'s> Pen<'s> {
    pub(super) fn new(sheet: &'s mut Worksheet) -> Self {
        Self { sheet }
    }

    /// `text`, as text whatever it starts with.
    pub(super) fn text(&mut self, row: u32, col: u16, text: &str) -> Result<(), XlsxError> {
        self.styled(row, col, text, Look::default())
    }

    /// `text` in bold.
    pub(super) fn strong(&mut self, row: u32, col: u16, text: &str) -> Result<(), XlsxError> {
        let look = Look {
            strong: true,
            ..Look::default()
        };
        self.styled(row, col, text, look)
    }

    /// The cover's title.
    pub(super) fn title(&mut self, row: u32, col: u16, text: &str) -> Result<(), XlsxError> {
        self.put(row, col, text, Format::new().set_bold().set_font_size(14))
    }

    /// `text`, looking like `look`.
    pub(super) fn styled(
        &mut self,
        row: u32,
        col: u16,
        text: &str,
        look: Look,
    ) -> Result<(), XlsxError> {
        self.put(row, col, text, look.format())
    }

    fn put(&mut self, row: u32, col: u16, text: &str, format: Format) -> Result<(), XlsxError> {
        if text.is_empty() {
            return Ok(());
        }
        let text = plain(clip(text, MAX_TEXT));
        // Excel turns `=1+1` into a formula when its cell is edited, unless
        // the cell says it is text.
        let format = if text.starts_with(['=', '+', '-', '@']) {
            format.set_quote_prefix()
        } else {
            format
        };
        self.sheet
            .write_string_with_format(row, col, text, &format)?;
        Ok(())
    }

    /// `value` as a number shown through `number_format`.
    pub(super) fn amount(
        &mut self,
        row: u32,
        col: u16,
        value: Dec,
        number_format: &str,
        look: Look,
    ) -> Result<(), XlsxError> {
        let format = Look {
            right: true,
            ..look
        }
        .format()
        .set_num_format(number_format);
        self.sheet
            .write_number_with_format(row, col, number(value), &format)?;
        Ok(())
    }

    /// `day` as a date shown through `number_format`; as text where Excel has
    /// no such date.
    pub(super) fn day(
        &mut self,
        row: u32,
        col: u16,
        day: Day,
        number_format: &str,
        look: Look,
    ) -> Result<(), XlsxError> {
        let Some(date) = excel_day(day) else {
            return self.styled(row, col, &day.iso(), look);
        };
        let align = if look.right {
            FormatAlign::Right
        } else {
            FormatAlign::Left
        };
        let format = look.format().set_align(align).set_num_format(number_format);
        self.sheet
            .write_datetime_with_format(row, col, date, &format)?;
        Ok(())
    }

    /// A date and time, to the minute.
    pub(super) fn moment(
        &mut self,
        row: u32,
        col: u16,
        at: &ExcelDateTime,
    ) -> Result<(), XlsxError> {
        let format = Format::new()
            .set_num_format("yyyy-mm-dd hh:mm")
            .set_align(FormatAlign::Left);
        self.sheet
            .write_datetime_with_format(row, col, at, &format)?;
        Ok(())
    }

    /// Column `col`'s width, in characters.
    pub(super) fn width(&mut self, col: u16, chars: u16) -> Result<(), XlsxError> {
        self.sheet.set_column_width(col, chars)?;
        Ok(())
    }

    /// Keep the header row in sight, and on every printed page.
    pub(super) fn header_stays(&mut self) -> Result<(), XlsxError> {
        self.sheet.set_freeze_panes(1, 0)?;
        self.sheet.set_repeat_rows(0, 0)?;
        Ok(())
    }

    /// Put a chart with its top left corner on a cell.
    pub(super) fn chart(
        &mut self,
        row: u32,
        col: u16,
        chart: &rust_xlsxwriter::Chart,
    ) -> Result<(), XlsxError> {
        self.sheet.insert_chart(row, col, chart)?;
        Ok(())
    }

    /// Print across the page, as wide as it is.
    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn page(&mut self) -> Result<(), XlsxError> {
        self.sheet.set_landscape();
        self.sheet.set_print_fit_to_pages(1, 0);
        Ok(())
    }
}
