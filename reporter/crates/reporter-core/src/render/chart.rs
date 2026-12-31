//! A display as a spreadsheet chart: what [`crate::workbook`] needs to draw
//! in Excel what the SVG shows, with exact values to put in cells.
//!
//! Each kind that Excel can draw fills this from the same values it draws its
//! canvas with (folded, coloured, accumulated, in the one commodity the chart
//! shows), so the workbook and the screen can't disagree. The other kinds
//! (calendars, streaks, goals, single numbers) have none: their sheet holds
//! their table.

use ledgeline_core::Dec;

use super::data::{Fmt, Frame, Grain, Series};
use super::dates::Day;
use super::options::{Common, Labels, Legend};
use super::theme;

/// The kinds of chart Excel has that Reporter draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `Bar`: a column per series and period.
    Columns {
        /// On top of each other rather than side by side.
        stacked: bool,
    },
    /// `Bar horizontal`.
    Bars {
        /// On top of each other rather than side by side.
        stacked: bool,
    },
    /// `Top`: one bar per row, largest first, its value at the tip.
    Ranked,
    /// `Line`, with a wash under each line for `area`.
    Lines {
        /// The wash.
        area: bool,
        /// A dot on each point.
        dots: bool,
    },
    /// `Pie`: one slice per row, largest first.
    Pie {
        /// A hole in the middle.
        donut: bool,
    },
}

/// One place on the category axis: a period, a day, or for a pie and a `Top`
/// a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    /// The full name (an account).
    pub name: String,
    /// The name shown.
    pub label: String,
    /// Its first day, when it is dated.
    pub day: Option<Day>,
}

/// One series, with a value for each category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Values {
    /// The full name (an account).
    pub name: String,
    /// The name shown.
    pub label: String,
    /// `#rrggbb`.
    pub color: &'static str,
    /// One per category.
    pub values: Vec<Dec>,
}

/// A display as Excel would draw it.
#[derive(Debug, Clone)]
pub struct Chart {
    /// What kind.
    pub shape: Shape,
    /// `title=`.
    pub title: Option<String>,
    /// What it shows, in words.
    pub alt: String,
    /// The category axis, in order.
    pub categories: Vec<Category>,
    /// How regular the categories are.
    pub grain: Grain,
    /// The series, in legend order; a pie and a `Top` have one.
    pub series: Vec<Values>,
    /// A pie's and a `Top`'s colour per category, `#rrggbb`; else empty.
    pub colors: Vec<&'static str>,
    /// `goal-line=`: its value and what it says.
    pub goal: Option<(Dec, String)>,
    /// Where the legend goes, when there is one.
    pub legend: Option<Legend>,
    /// The value on every mark.
    pub labels: bool,
    /// The value at the end of each line.
    pub end_labels: bool,
    /// The one commodity it shows.
    pub commodity: String,
    /// How its values are written.
    pub fmt: Fmt,
    /// The value axis' decimals.
    pub axis_places: u32,
    /// `height=`, in px.
    pub height: Option<u32>,
}

impl Chart {
    /// A chart of `series` over `frame`'s points.
    pub(super) fn of_periods(
        shape: Shape,
        frame: &Frame,
        series: &[Series],
        common: &Common,
    ) -> Self {
        let categories = frame
            .points
            .iter()
            .map(|point| Category {
                name: point.key.clone(),
                label: point.label.clone(),
                day: point.start,
            })
            .collect();
        let series = series
            .iter()
            .map(|s| Values {
                name: s.name.clone(),
                label: s.label.clone(),
                color: theme::color(&s.color).light,
                values: s.values.clone(),
            })
            .collect();
        Self {
            categories,
            series,
            grain: frame.grain,
            ..Self::empty(shape, frame, common)
        }
    }

    /// A chart of `rows`' `values`, one category each.
    pub(super) fn of_rows(
        shape: Shape,
        frame: &Frame,
        rows: &[Series],
        values: Vec<Dec>,
        common: &Common,
    ) -> Self {
        let categories = rows
            .iter()
            .map(|row| Category {
                name: row.name.clone(),
                label: row.label.clone(),
                day: None,
            })
            .collect();
        let colors: Vec<&str> = rows.iter().map(|r| theme::color(&r.color).light).collect();
        Self {
            categories,
            series: vec![Values {
                name: String::new(),
                label: "Total".to_string(),
                color: colors.first().copied().unwrap_or_default(),
                values,
            }],
            colors,
            ..Self::empty(shape, frame, common)
        }
    }

    fn empty(shape: Shape, frame: &Frame, common: &Common) -> Self {
        Self {
            shape,
            title: common.title.clone().filter(|t| !t.trim().is_empty()),
            alt: String::new(),
            categories: Vec::new(),
            grain: Grain::Other,
            series: Vec::new(),
            colors: Vec::new(),
            goal: None,
            legend: None,
            labels: common.labels == Labels::On,
            end_labels: false,
            commodity: frame.commodity.clone(),
            fmt: frame.fmt.clone(),
            axis_places: 0,
            height: common.height,
        }
    }

    /// Whether every category is a different day of the same year.
    #[must_use]
    pub fn one_year(&self) -> bool {
        let mut years = self.categories.iter().map(|c| c.day.map(|d| d.ymd().0));
        let first = years.next().flatten();
        first.is_some() && years.all(|year| year == first)
    }
}
