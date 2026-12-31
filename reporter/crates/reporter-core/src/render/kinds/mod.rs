//! One module per display kind, and what they share: the heading, the
//! legend, the value axis and the empty state.

mod bars;
mod calendar;
mod goal;
mod line;
mod pie;
mod streak;
mod table;
mod tiles;
mod top;

use super::data::{Fmt, Series};
use super::metrics;
use super::options::{KindOptions, Legend, Options};
use super::scale::{Linear, Ticks};
use super::svg::{Anchor, Canvas, Font};
use super::{Drawn, RenderContext, figure, theme};
use crate::Warning;
use crate::blocks::KindId;
use crate::grammar::Display;
use crate::table::DataTable;
pub(crate) use tiles::meter_state;

/// Draw `id` with its options.
pub(crate) fn draw(
    id: KindId,
    options: &Options,
    display: Option<&Display>,
    table: &DataTable,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let common = &options.common;
    let mut drawn = match &options.kind {
        KindOptions::Table(o) => table::draw(table, o, common, warnings),
        KindOptions::Template(o) => {
            let given = display.map_or(&[][..], |d| d.options.as_slice());
            table::template(table, o, common, given, ctx, warnings)
        }
        KindOptions::Value(o) => tiles::value(table, o, common, ctx, warnings),
        KindOptions::ValueChange(o) => tiles::change(table, *o, common, ctx, warnings),
        KindOptions::Average(o) => tiles::average(table, *o, common, ctx, warnings),
        KindOptions::Top(o) => top::draw(table, *o, common, ctx, warnings),
        KindOptions::Bar(o) => bars::draw(table, o, common, ctx, warnings),
        KindOptions::Line(o) => line::draw(table, o, common, ctx, warnings),
        KindOptions::Pie(o) => pie::draw(table, *o, common, ctx, warnings),
        KindOptions::ActualVsGoal(o) => goal::draw(table, *o, common, ctx, warnings),
        KindOptions::Streak(o) => streak::draw(table, *o, common, ctx, warnings),
        KindOptions::Calendar(o) => calendar::draw(table, o, common, ctx, warnings),
    };
    if drawn.title.is_empty() {
        drawn.title = format!("{id:?}");
    }
    drawn
}

/// Padding around a chart.
pub(super) const PAD: f64 = 12.0;
/// Axis and label text size.
pub(super) const SMALL: f64 = 11.0;
/// Body text size.
pub(super) const BODY: f64 = 12.0;
/// The visible title's size.
pub(super) const TITLE: f64 = 13.0;

/// Draw `title=` at the top; returns the y where the chart starts.
pub(super) fn heading(c: &mut Canvas, title: Option<&str>) -> f64 {
    match title {
        Some(t) if !t.is_empty() => {
            let text = metrics::truncate(t, TITLE, c.width - 2.0 * PAD);
            c.text(
                PAD,
                PAD + TITLE,
                &text,
                Anchor::Start,
                Font::bold(TITLE),
                "tx",
            );
            PAD + TITLE + 10.0
        }
        _ => PAD,
    }
}

/// Why kind `id` has no figure.
pub(super) fn no_figure(id: KindId) -> String {
    figure::why_not(id).unwrap_or_default().to_string()
}

/// A short block that says there's nothing to draw.
pub(super) fn empty(ctx: &RenderContext, title: Option<&str>, kind: &str, message: &str) -> Drawn {
    let width = ctx.width_px().min(480.0);
    let mut c = Canvas::new(width, 0.0);
    let top = heading(&mut c, title);
    c.height = top + 44.0;
    c.text(
        width / 2.0,
        top + 24.0,
        message,
        Anchor::Middle,
        Font::plain(BODY),
        "tm",
    );
    Drawn {
        canvas: Some(c),
        chart: None,
        figure: Err(message.to_string()),
        html: None,
        title: title.map_or_else(|| kind.to_string(), str::to_string),
        alt: format!("{kind}: {message}"),
    }
}

/// A legend entry.
pub(super) struct LegendItem {
    pub label: String,
    pub color: String,
    /// A line key (line charts) rather than a swatch (bars, areas, slices).
    pub line: bool,
}

impl LegendItem {
    pub fn of(series: &Series, line: bool) -> Self {
        Self {
            label: series.label.clone(),
            color: series.color.clone(),
            line,
        }
    }
}

const SWATCH: f64 = 10.0;
const KEY_GAP: f64 = 6.0;
const ITEM_GAP: f64 = 16.0;
const LEGEND_ROW: f64 = 18.0;
/// The longest a legend label may be.
const LEGEND_MAX: f64 = 180.0;

fn item_width(item: &LegendItem) -> f64 {
    let label = metrics::truncate(&item.label, SMALL, LEGEND_MAX);
    SWATCH + KEY_GAP + metrics::width(&label, SMALL)
}

/// Whether a legend is drawn for `count` series, and where.
pub(super) fn legend_place(legend: Legend, count: usize) -> Option<Legend> {
    match legend {
        Legend::Off => None,
        Legend::Auto if count < 2 => None,
        Legend::Auto | Legend::Bottom => Some(Legend::Bottom),
        Legend::Right => Some(Legend::Right),
    }
}

/// A legend's size: wrapped rows across `max_w` (bottom) or one column
/// (right).
pub(super) fn legend_size(items: &[LegendItem], max_w: f64, right: bool) -> (f64, f64) {
    if items.is_empty() {
        return (0.0, 0.0);
    }
    if right {
        let w = items.iter().map(item_width).fold(0.0, f64::max);
        return (w, items.len() as f64 * LEGEND_ROW);
    }
    let mut rows = 1.0;
    let mut x = 0.0;
    for item in items {
        let w = item_width(item);
        if x > 0.0 && x + w > max_w {
            rows += 1.0;
            x = 0.0;
        }
        x += w + ITEM_GAP;
    }
    (max_w, rows * LEGEND_ROW)
}

/// Draw a legend with its top-left at `(x, y)`.
pub(super) fn draw_legend(
    c: &mut Canvas,
    items: &[LegendItem],
    x: f64,
    y: f64,
    max_w: f64,
    right: bool,
) {
    c.open_hidden();
    let (mut cx, mut cy) = (x, y);
    for item in items {
        let w = item_width(item);
        if !right && cx > x && cx + w > x + max_w {
            cx = x;
            cy += LEGEND_ROW;
        }
        let mid = cy + LEGEND_ROW / 2.0;
        if item.line {
            c.line(
                cx,
                mid,
                cx + SWATCH,
                mid,
                &theme::stroke_of(&item.color),
                2.0,
            );
        } else {
            c.rect(cx, mid - SWATCH / 2.0, SWATCH, SWATCH, 2.0, &item.color);
        }
        let label = metrics::truncate(&item.label, SMALL, LEGEND_MAX);
        c.text(
            cx + SWATCH + KEY_GAP,
            mid + 4.0,
            &label,
            Anchor::Start,
            Font::plain(SMALL),
            "tm",
        );
        if right {
            cy += LEGEND_ROW;
        } else {
            cx += w + ITEM_GAP;
        }
    }
    c.close();
}

/// Whether an axis reaching `ticks` shows compact labels (dataviz: in full
/// under 10,000).
pub(in super::super) fn compact(ticks: &Ticks) -> bool {
    ticks.min.abs().max(ticks.max.abs()) >= 10_000.0
}

/// The widest label on a value axis.
pub(super) fn tick_label_width(ticks: &Ticks, fmt: &Fmt) -> f64 {
    let compact = compact(ticks);
    ticks
        .values
        .iter()
        .map(|v| metrics::width(&fmt.tick(*v, ticks.step, compact), SMALL))
        .fold(0.0, f64::max)
}

/// Horizontal gridlines and their labels at the left of `x0` (a vertical
/// value axis), with the zero line stronger.
pub(super) fn y_grid(c: &mut Canvas, ticks: &Ticks, y: &Linear, x0: f64, x1: f64, fmt: &Fmt) {
    let compact = compact(ticks);
    c.open_hidden();
    for v in &ticks.values {
        let py = y.at(*v);
        let class = if *v == 0.0 { "l-ax" } else { "l-gr" };
        c.line(x0, py, x1, py, class, 1.0);
        c.text(
            x0 - 6.0,
            py + 4.0,
            &fmt.tick(*v, ticks.step, compact),
            Anchor::End,
            Font::num(SMALL),
            "tm",
        );
    }
    c.close();
}

/// Vertical gridlines and their labels under `y1` (a horizontal value axis).
pub(super) fn x_grid(c: &mut Canvas, ticks: &Ticks, x: &Linear, y0: f64, y1: f64, fmt: &Fmt) {
    let compact = compact(ticks);
    let widest = tick_label_width(ticks, fmt) + 8.0;
    let spacing = (x.at(ticks.step) - x.at(0.0)).abs();
    // Thin the labels (never the lines) when they would touch.
    let every = if spacing > 0.0 {
        (widest / spacing).ceil().max(1.0)
    } else {
        1.0
    };
    c.open_hidden();
    for (i, v) in ticks.values.iter().enumerate() {
        let px = x.at(*v);
        let class = if *v == 0.0 { "l-ax" } else { "l-gr" };
        c.line(px, y0, px, y1, class, 1.0);
        #[allow(clippy::cast_precision_loss)]
        if (i as f64) % every == 0.0 {
            c.text(
                px,
                y1 + 14.0,
                &fmt.tick(*v, ticks.step, compact),
                Anchor::Middle,
                Font::num(SMALL),
                "tm",
            );
        }
    }
    c.close();
}

/// Category labels under a band axis: every `step`th label, chosen so the
/// labels never overlap; labels wider than a band's share are truncated.
pub(super) fn x_categories(c: &mut Canvas, labels: &[String], centers: &[f64], y: f64, avail: f64) {
    if labels.is_empty() {
        return;
    }
    let max_label = (avail / 2.0).max(24.0);
    let texts: Vec<String> = labels
        .iter()
        .map(|l| metrics::truncate(l, SMALL, max_label))
        .collect();
    let widest = texts
        .iter()
        .map(|t| metrics::width(t, SMALL))
        .fold(0.0, f64::max)
        + 12.0;
    // The average spacing (points of a register are irregular).
    let spacing = if centers.len() > 1 {
        (centers[centers.len() - 1] - centers[0]).abs() / (centers.len() - 1) as f64
    } else {
        avail
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let step = if spacing > 0.0 {
        (widest / spacing).ceil().max(1.0) as usize
    } else {
        1
    };
    c.open_hidden();
    // Count back from the last label, so the latest period is always named.
    let last = texts.len() - 1;
    for (i, (text, x)) in texts.iter().zip(centers).enumerate() {
        if (last - i).is_multiple_of(step) {
            c.text(*x, y, text, Anchor::Middle, Font::num(SMALL), "tm");
        }
    }
    c.close();
}

/// The chart's own name for `<title>`: `title=`, else what it shows.
pub(super) fn chart_title(title: Option<&str>, fallback: impl FnOnce() -> String) -> String {
    title.map_or_else(fallback, str::to_string)
}

/// A height from `height=`, the context hint, or the kind's default.
pub(super) fn height(common_height: Option<u32>, ctx: &RenderContext, default: f64) -> f64 {
    common_height
        .or(ctx.height)
        .map_or(default, |h| f64::from(h.clamp(60, 1200)))
}

/// Series names for alt text (`food, rent and 2 more`).
pub(super) fn name_list(series: &[Series]) -> String {
    let names: Vec<&str> = series.iter().map(|s| s.label.as_str()).collect();
    match names.as_slice() {
        [] => "nothing".to_string(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}
