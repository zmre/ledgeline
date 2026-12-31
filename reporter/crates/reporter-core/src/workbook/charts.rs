//! A sheet's charts, drawn by Excel from cells of the same sheet.
//!
//! A chart points at the table's own cells when they hold exactly what it
//! draws. Often they don't: small accounts are folded into "(other)", a pie is
//! sorted by size, income has its sign flipped, a line adds up as it goes. Its
//! figures are then written under it, as drawn, and it points at those.
//!
//! The charts sit to the right of a narrow or a long table, and under a wide
//! one, so that they are in sight when the sheet opens.

use ledgeline_core::Dec;
use rust_xlsxwriter::{
    Chart as Drawing, ChartAxisCrossing, ChartAxisLabelPosition, ChartDataLabel,
    ChartDataLabelPosition, ChartFont, ChartFormat, ChartLegendPosition, ChartLine,
    ChartLineDashType, ChartMarker, ChartMarkerType, ChartPoint, ChartSolidFill, ChartType,
    XlsxError,
};

use super::Sheet;
use super::cells::{Look, Pen, number};
use super::grid::{Cell, DAY, Grid, MONTH, YEAR};
use super::names::literal;
use crate::render::chart::{Category, Chart, Shape};
use crate::render::data::Grain;
use crate::render::options::Legend;

/// Ink, from the light theme the colours are from.
const INK: &str = "#18181B";
const MUTED: &str = "#6C6C71";
const HAIRLINE: &str = "#E7E7E8";
const SURFACE: &str = "#FFFFFF";

/// A chart's width in px, and a row's height.
const WIDTH: u32 = 640;
const ROW: u32 = 20;
/// The widest a table may be, in characters, with its charts beside it.
const BESIDE: usize = 80;
/// The most rows a table may have with its charts under it.
const UNDER: usize = 30;
/// A slice smaller than this has no percentage on it: they would overlap.
const SMALLEST_LABEL: f64 = 0.04;

/// Some cells of the sheet: first row, first column, last row, last column.
type Area = (u32, u16, u32, u16);

/// Where a chart's figures are.
#[derive(Debug, PartialEq, Eq)]
struct Figures {
    categories: Area,
    /// One per series.
    values: Vec<Area>,
    /// The cells holding the series' names; `None` when the table names them
    /// in full and the chart in short.
    names: Option<Vec<(u32, u16)>>,
    goal: Option<Area>,
}

/// Draw `sheet`'s charts on it.
pub(super) fn write(
    pen: &mut Pen<'_>,
    name: &str,
    grid: &Grid,
    sheet: &Sheet<'_>,
) -> Result<(), XlsxError> {
    let charts: Vec<&Chart> = sheet
        .charts
        .iter()
        .filter_map(|c| c.chart.as_ref())
        .collect();
    if charts.is_empty() {
        return Ok(());
    }
    let width: usize = grid.widths.iter().map(|w| usize::from(*w)).sum();
    let columns = u16::try_from(grid.widths.len()).unwrap_or(u16::MAX);
    let beside = width <= BESIDE || grid.rows.len() > UNDER;
    let (top, left) = if beside {
        pen.width(columns, 3)?;
        (0, columns.saturating_add(1))
    } else {
        (Grid::sheet_row(grid.rows.len()) + 1, 0)
    };

    // The charts first, one under another, then the figures they need.
    let heights: Vec<u32> = charts.iter().map(|chart| height(chart)).collect();
    let mut row = top;
    let places: Vec<u32> = heights
        .iter()
        .map(|height| {
            let at = row;
            row += height.div_ceil(ROW) + 1;
            at
        })
        .collect();
    let mut widest = 0;
    for ((chart, height), at) in charts.iter().zip(&heights).zip(&places) {
        let figures = match in_table(chart, grid) {
            Some(figures) => figures,
            None => {
                let figures = write_figures(pen, chart, &sheet.title, (row, left))?;
                row += u32::try_from(chart.categories.len()).unwrap_or(0) + 3;
                widest = widest.max(chart.series.len() + usize::from(chart.goal.is_some()));
                figures
            }
        };
        let mut drawing = draw(chart, name, &figures, &sheet.title);
        drawing.set_width(WIDTH).set_height(*height);
        pen.chart(*at, left, &drawing)?;
    }
    if widest > 0 {
        let from = if beside {
            pen.width(left, 30)?;
            left + 1
        } else {
            columns
        };
        let to = left.saturating_add(u16::try_from(widest).unwrap_or(0));
        for col in from..=to {
            pen.width(col, 16)?;
        }
    }
    Ok(())
}

/// How tall a chart is: `height=`, else by its kind and what is in it.
fn height(chart: &Chart) -> u32 {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let categories = count(chart.categories.len());
    let default = match chart.shape {
        Shape::Columns { .. } | Shape::Lines { .. } | Shape::Pie { .. } => 340,
        Shape::Ranked => categories.saturating_mul(28).saturating_add(60),
        Shape::Bars { stacked } => {
            let bars = if stacked {
                1
            } else {
                count(chart.series.len())
            };
            categories
                .saturating_mul(bars.saturating_mul(16).saturating_add(12))
                .saturating_add(120)
        }
    };
    chart.height.unwrap_or(default).clamp(180, 1200)
}

/// The table's own cells for `chart`, when they hold what it draws: every
/// category in one unbroken run and every value the same.
fn in_table(chart: &Chart, grid: &Grid) -> Option<Figures> {
    if chart.goal.is_some() || chart.categories.is_empty() {
        return None;
    }
    let holds = |cell: Option<&Cell>, value: Dec| {
        matches!(cell, Some(Cell::Amount(q))
            if q.value == value && (q.commodity == chart.commodity || value.is_zero()))
    };
    let first = grid.text_columns;
    match (chart.shape, grid.detail) {
        (Shape::Ranked | Shape::Pie { .. }, _) => {
            let values = &chart.series.first()?.values;
            let start = grid
                .rows
                .iter()
                .position(|row| !row.strong && named(row, &chart.categories[0]))?;
            let rows = grid.rows.get(start..start + values.len())?;
            let same = rows
                .iter()
                .zip(&chart.categories)
                .all(|(row, category)| !row.strong && named(row, category));
            let col = (first..grid.header.len()).find(|&col| {
                rows.iter()
                    .zip(values)
                    .all(|(r, v)| holds(r.cells.get(col), *v))
            })?;
            let last = start + values.len() - 1;
            same.then(|| Figures {
                categories: area((start, last), (0, 0)),
                values: vec![area((start, last), (col, col))],
                names: Some(Vec::new()),
                goal: None,
            })
        }
        // A register's readings: one row per day, the last column its level.
        (_, true) => {
            let [series] = chart.series.as_slice() else {
                return None;
            };
            let day = |row: &super::grid::GridRow| match row.cells.first() {
                Some(Cell::Day(day)) => Some(*day),
                _ => None,
            };
            let start = grid
                .rows
                .iter()
                .position(|row| day(row).is_some() && day(row) == chart.categories[0].day)?;
            let rows = grid.rows.get(start..start + series.values.len())?;
            let col = grid.header.len().checked_sub(1)?;
            let same = rows
                .iter()
                .zip(chart.categories.iter().zip(&series.values))
                .all(|(row, (category, value))| {
                    day(row).is_some()
                        && day(row) == category.day
                        && holds(row.cells.get(col), *value)
                });
            // A second posting on the last day would follow with no date.
            let last = start + series.values.len() - 1;
            let ends = grid
                .rows
                .get(last + 1)
                .is_none_or(|row| row.strong || day(row).is_some());
            (same && ends).then(|| Figures {
                categories: area((start, last), (0, 0)),
                values: vec![area((start, last), (col, col))],
                names: None,
                goal: None,
            })
        }
        (_, false) => {
            if !grid.one_per_period {
                return None;
            }
            let last = first + chart.categories.len() - 1;
            let rows: Vec<usize> = chart
                .series
                .iter()
                .map(|series| {
                    grid.rows.iter().position(|row| {
                        row.series == series.name
                            && series
                                .values
                                .iter()
                                .enumerate()
                                .all(|(i, value)| holds(row.cells.get(first + i), *value))
                    })
                })
                .collect::<Option<_>>()?;
            let named = rows.iter().zip(&chart.series).all(|(&row, series)| {
                matches!(grid.rows[row].cells.first(), Some(Cell::Text(text)) if *text == series.label)
            });
            Some(Figures {
                categories: header_area(first, last),
                values: rows
                    .iter()
                    .map(|&row| area((row, row), (first, last)))
                    .collect(),
                names: named.then(|| rows.iter().map(|&row| (Grid::sheet_row(row), 0)).collect()),
                goal: None,
            })
        }
    }
}

/// Whether the table shows `row` under the name the chart gives `category`.
fn named(row: &super::grid::GridRow, category: &Category) -> bool {
    matches!(row.cells.first(), Some(Cell::Text(text)) if *text == category.label)
}

fn area(rows: (usize, usize), cols: (usize, usize)) -> Area {
    let col = |c: usize| u16::try_from(c).unwrap_or(u16::MAX);
    (
        Grid::sheet_row(rows.0),
        col(cols.0),
        Grid::sheet_row(rows.1),
        col(cols.1),
    )
}

fn header_area(first: usize, last: usize) -> Area {
    let (_, first, _, last) = area((0, 0), (first, last));
    (0, first, 0, last)
}

/// Write what `chart` draws at `at`: a heading, the series' names, then a row
/// per category.
fn write_figures(
    pen: &mut Pen<'_>,
    chart: &Chart,
    sheet_title: &str,
    at: (u32, u16),
) -> Result<Figures, XlsxError> {
    let (top, left) = at;
    let title = chart.title.as_deref().unwrap_or(sheet_title);
    pen.strong(top, left, &format!("In the chart: {title}"))?;
    let head = Look {
        header: true,
        ..Look::default()
    };
    let head_right = Look {
        right: true,
        ..head
    };
    let first = top + 2;
    let last = top + 1 + u32::try_from(chart.categories.len()).unwrap_or(0);
    let heading = match chart.shape {
        Shape::Ranked | Shape::Pie { .. } => "Name",
        _ if chart.categories.iter().all(|c| c.day.is_some()) => "Date",
        _ => "Period",
    };
    pen.styled(top + 1, left, heading, head)?;
    let format = category_format(chart.grain);
    for (row, category) in (first..).zip(&chart.categories) {
        match (category.day, format) {
            (Some(day), Some(format)) => pen.day(row, left, day, format, Look::default())?,
            _ => pen.text(row, left, &category.label)?,
        }
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for (col, series) in (left + 1..).zip(&chart.series) {
        // A blank name (a register of postings with none) still heads a column.
        let label = if series.label.trim().is_empty() {
            "Value"
        } else {
            &series.label
        };
        pen.styled(top + 1, col, label, head_right)?;
        for (row, value) in (first..).zip(&series.values) {
            let format = chart.fmt.excel(chart.fmt.places(*value));
            pen.amount(row, col, *value, &format, Look::default())?;
        }
        names.push((top + 1, col));
        values.push((first, col, last, col));
    }
    let goal = match &chart.goal {
        Some((goal, _)) => {
            let col = left + 1 + u16::try_from(chart.series.len()).unwrap_or(0);
            pen.styled(top + 1, col, "Goal", head_right)?;
            let format = chart.fmt.excel(chart.fmt.places(*goal));
            for row in first..=last {
                pen.amount(row, col, *goal, &format, Look::default())?;
            }
            Some((first, col, last, col))
        }
        None => None,
    };
    Ok(Figures {
        categories: (first, left, last, left),
        values,
        names: Some(names),
        goal,
    })
}

/// How the figures write a period's first day; `None` when its label says
/// more (`Q1 2026`).
fn category_format(grain: Grain) -> Option<&'static str> {
    match grain {
        Grain::Day | Grain::Week | Grain::Dated => Some(DAY),
        Grain::Month => Some(MONTH),
        Grain::Year => Some(YEAR),
        Grain::Quarter | Grain::Other => None,
    }
}

/// How the category axis writes a period's first day, as the screen does.
fn axis_format(chart: &Chart) -> Option<&'static str> {
    let one_year = chart.one_year();
    match chart.grain {
        Grain::Day | Grain::Week if one_year => Some("mmm d"),
        Grain::Day | Grain::Week => Some("mmm d, yy"),
        Grain::Dated if one_year => Some("mmm d"),
        Grain::Dated => Some("mmm yy"),
        Grain::Month if one_year => Some("mmm"),
        Grain::Month => Some("mmm yy"),
        Grain::Year => Some(YEAR),
        Grain::Quarter | Grain::Other => None,
    }
}

fn font(size: u8, color: &str) -> ChartFont {
    let mut font = ChartFont::new();
    font.set_size(size).set_color(color).unset_bold();
    font
}

fn fill(color: &str) -> ChartFormat {
    let mut format = ChartFormat::new();
    format.set_solid_fill(ChartSolidFill::new().set_color(color));
    format
}

fn stroke(color: &str, width: f64) -> ChartFormat {
    let mut format = ChartFormat::new();
    format.set_line(ChartLine::new().set_color(color).set_width(width));
    format
}

/// `chart` as Excel's own, pointing at `figures` on the sheet `name`.
fn draw(chart: &Chart, name: &str, figures: &Figures, sheet_title: &str) -> Drawing {
    let kind = match chart.shape {
        Shape::Columns { stacked: false } => ChartType::Column,
        Shape::Columns { stacked: true } => ChartType::ColumnStacked,
        Shape::Bars { stacked: true } => ChartType::BarStacked,
        Shape::Bars { stacked: false } | Shape::Ranked => ChartType::Bar,
        Shape::Lines { area: false, .. } => ChartType::Line,
        Shape::Lines { area: true, .. } => ChartType::Area,
        Shape::Pie { donut: false } => ChartType::Pie,
        Shape::Pie { donut: true } => ChartType::Doughnut,
    };
    let mut drawing = Drawing::new(kind);
    if matches!(chart.shape, Shape::Pie { donut: true }) {
        drawing.set_hole_size(60);
    }
    let title = chart.title.as_deref().unwrap_or(sheet_title);
    let mut bold = font(13, INK);
    bold.set_bold();
    drawing.title().set_name(&literal(title)).set_font(&bold);
    drawing.chart_area().set_format(&mut {
        let mut format = fill(SURFACE);
        format.set_border(ChartLine::new().set_color(HAIRLINE).set_width(0.75));
        format
    });
    drawing.set_alt_text(super::names::plain(&chart.alt));

    for (i, (series, values)) in chart.series.iter().zip(&figures.values).enumerate() {
        let added = drawing.add_series();
        added
            .set_categories(on(name, figures.categories))
            .set_values(on(name, *values));
        match figures.names.as_ref().map(|names| names.get(i)) {
            Some(Some(&(row, col))) => {
                added.set_name((name, row, col));
            }
            // A pie's and a `Top`'s one series has no name to show.
            Some(None) => {}
            None => {
                added.set_name(&literal(&series.label));
            }
        }
        style(added, chart, series.color, &series.values);
    }
    goal_line(&mut drawing, chart, name, figures);
    axes(&mut drawing, chart);
    match chart.legend {
        Some(place) => {
            let pie = matches!(chart.shape, Shape::Pie { .. });
            // A pie's is beside it, where the page has room for it too.
            let position = if place == Legend::Right || pie {
                ChartLegendPosition::Right
            } else {
                ChartLegendPosition::Bottom
            };
            drawing
                .legend()
                .set_position(position)
                .set_font(&font(9, MUTED));
        }
        None => {
            drawing.legend().set_hidden();
        }
    }
    drawing
}

fn on(sheet: &str, (r1, c1, r2, c2): Area) -> (&str, u32, u16, u32, u16) {
    (sheet, r1, c1, r2, c2)
}

/// One series' colours, marks and labels.
fn style(
    added: &mut rust_xlsxwriter::ChartSeries,
    chart: &Chart,
    color: &'static str,
    values: &[Dec],
) {
    let places = values
        .iter()
        .map(|v| chart.fmt.places(*v))
        .max()
        .unwrap_or(0);
    let mut label = ChartDataLabel::new();
    label
        .show_value()
        .set_num_format(chart.fmt.excel(places))
        .set_font(&font(9, MUTED));
    match chart.shape {
        Shape::Columns { stacked } | Shape::Bars { stacked } => {
            added
                .set_format(&mut fill(color))
                .set_gap(60)
                .set_overlap(if stacked { 100 } else { 0 });
            if chart.labels {
                label.set_position(if stacked {
                    ChartDataLabelPosition::Center
                } else {
                    ChartDataLabelPosition::OutsideEnd
                });
                added.set_data_label(&label);
            }
        }
        Shape::Ranked => {
            added.set_format(&mut fill(color)).set_gap(60);
            if chart.colors.iter().any(|c| *c != color) {
                added.set_points(&points(&chart.colors, None));
            }
            if chart.labels {
                label.set_position(ChartDataLabelPosition::OutsideEnd);
                added.set_data_label(&label);
            }
        }
        Shape::Lines { area, dots } => {
            if area {
                let mut wash = ChartFormat::new();
                wash.set_solid_fill(ChartSolidFill::new().set_color(color).set_transparency(85))
                    .set_border(ChartLine::new().set_color(color).set_width(1.5));
                added.set_format(&mut wash);
            } else {
                added.set_format(&mut stroke(color, 2.0));
                let mut marker = ChartMarker::new();
                if dots {
                    marker
                        .set_type(ChartMarkerType::Circle)
                        .set_size(6)
                        .set_format(&mut fill(color));
                } else {
                    marker.set_none();
                }
                added.set_marker(&marker);
                if chart.end_labels {
                    label.set_position(ChartDataLabelPosition::Above);
                    added.set_data_label(&label);
                    added.set_custom_data_labels(&only_last(values.len()));
                }
            }
        }
        Shape::Pie { donut } => {
            added.set_points(&points(&chart.colors, Some(SURFACE)));
            let mut share = ChartDataLabel::new();
            share
                .show_percentage()
                .set_num_format("0%")
                .set_font(&font(9, if donut { SURFACE } else { INK }));
            if !donut {
                share.set_position(ChartDataLabelPosition::OutsideEnd);
            }
            added.set_data_label(&share);
            let total: f64 = values.iter().map(|v| number(*v)).sum();
            let shown: Vec<ChartDataLabel> = values
                .iter()
                .map(|v| {
                    let mut own = ChartDataLabel::default();
                    if number(*v) < total * SMALLEST_LABEL {
                        own.set_hidden();
                    }
                    own.to_custom()
                })
                .collect();
            if shown.iter().any(|own| *own != ChartDataLabel::default()) {
                added.set_custom_data_labels(&shown);
            }
        }
    }
}

/// Labels for `count` points, all hidden but the last.
fn only_last(count: usize) -> Vec<ChartDataLabel> {
    (1..=count)
        .map(|n| {
            let mut label = ChartDataLabel::default();
            if n < count {
                label.set_hidden();
            }
            label.to_custom()
        })
        .collect()
}

/// A colour per point, with a gap of `edge` between them.
fn points(colors: &[&str], edge: Option<&str>) -> Vec<ChartPoint> {
    colors
        .iter()
        .map(|color| {
            let mut format = fill(color);
            if let Some(edge) = edge {
                format.set_border(ChartLine::new().set_color(edge).set_width(1.5));
            }
            ChartPoint::new().set_format(&mut format)
        })
        .collect()
}

/// `goal-line=`: a dashed line across, named at its end. A chart of bars
/// can't have a line across it in Excel; its goal is only in its figures.
fn goal_line(drawing: &mut Drawing, chart: &Chart, name: &str, figures: &Figures) {
    let (Some((_, says)), Some(goal)) = (&chart.goal, figures.goal) else {
        return;
    };
    if matches!(chart.shape, Shape::Bars { .. }) {
        return;
    }
    let count = chart.categories.len();
    let mut line = ChartFormat::new();
    line.set_line(
        ChartLine::new()
            .set_color(INK)
            .set_width(1.5)
            .set_dash_type(ChartLineDashType::Dash),
    );
    let mut label = ChartDataLabel::new();
    label
        .show_series_name()
        .set_position(ChartDataLabelPosition::Above)
        .set_font(&font(9, INK));
    let add = |on_chart: &mut Drawing| {
        on_chart
            .add_series()
            .set_categories(on(name, figures.categories))
            .set_values(on(name, goal))
            .set_name(&literal(says))
            .set_format(&mut line)
            .set_marker(ChartMarker::new().set_none())
            .set_data_label(&label)
            .set_custom_data_labels(&only_last(count))
            .delete_from_legend(true);
    };
    let mut add = add;
    if matches!(chart.shape, Shape::Lines { area: false, .. }) {
        add(drawing);
    } else {
        let mut over = Drawing::new(ChartType::Line);
        add(&mut over);
        drawing.combine(&over);
    }
}

fn axes(drawing: &mut Drawing, chart: &Chart) {
    if matches!(chart.shape, Shape::Pie { .. }) {
        return;
    }
    let small = font(9, MUTED);
    let hairline = {
        let mut line = ChartLine::new();
        line.set_color(HAIRLINE).set_width(0.75);
        line
    };
    // Bars run across, so the writer calls their category axis the y axis.
    let across = matches!(chart.shape, Shape::Bars { .. } | Shape::Ranked);
    let categories = if across {
        drawing.y_axis()
    } else {
        drawing.x_axis()
    };
    categories
        .set_font(&small)
        // Under the chart, not across it, when bars go below zero.
        .set_label_position(ChartAxisLabelPosition::Low)
        .set_major_gridlines(false)
        .set_format(&mut stroke(HAIRLINE, 0.75));
    if let Some(format) = axis_format(chart) {
        categories.set_num_format(format);
    }
    if chart.grain == Grain::Dated && !across {
        // Readings are irregular, so they stand apart as their days do.
        categories.set_date_axis(true);
    } else {
        categories.set_text_axis(true);
    }
    if across {
        // Excel starts a bar chart at the bottom, the report at the top. The
        // values stay along the bottom, which is now the last category's end.
        categories
            .set_reverse()
            .set_crossing(ChartAxisCrossing::Max);
    }
    let values = if across {
        drawing.x_axis()
    } else {
        drawing.y_axis()
    };
    values
        .set_font(&small)
        .set_num_format(chart.fmt.excel(chart.axis_places))
        .set_major_gridlines(true)
        .set_major_gridlines_line(&hairline);
    let mut bare = ChartFormat::new();
    bare.set_no_line();
    values.set_format(&mut bare);
    if chart.shape == Shape::Ranked {
        // Each bar has its value at its end.
        values.set_hidden(true).set_major_gridlines(false);
    }
}
