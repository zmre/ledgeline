//! `Pie`: the rows' totals as part of a whole, largest first, the slices
//! past `others-after` folded into "(other)", optionally a `donut` with the
//! total in its hole. Slices are separated by a 2px surface gap, and the
//! legend gives each slice's share, so no share is told by colour alone.

use std::f64::consts::{FRAC_PI_2, TAU};

use ledgeline_core::Dec;

use super::super::chart::{Chart, Shape};
use super::super::data::{Fmt, Frame, OTHER, Series, fold, percentage, px, sum};
use super::super::metrics;
use super::super::options::{Common, Legend, PieOptions};
use super::super::svg::{Anchor, Canvas, Font, Mark, n};
use super::super::theme;
use super::super::{Drawn, RenderContext};
use super::{
    BODY, LegendItem, PAD, chart_title, draw_legend, empty, heading, height, legend_place,
    legend_size, no_figure,
};
use crate::Warning;
use crate::blocks::KindId;
use crate::table::DataTable;

pub(super) fn draw(
    table: &DataTable,
    o: PieOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let frame = Frame::build(table, common, warnings);
    let (positive, negative): (Vec<Series>, Vec<Series>) = frame
        .series
        .iter()
        .filter(|s| !s.total.is_zero())
        .cloned()
        .partition(|s| s.total > Dec::zero());
    if !negative.is_empty() {
        let names: Vec<&str> = negative.iter().map(|s| s.label.as_str()).collect();
        warnings.push(Warning::new(
            None,
            format!(
                "a pie shows positive totals; left out: {}{}",
                names.join(", "),
                if positive.is_empty() {
                    " (try invert)"
                } else {
                    ""
                }
            ),
        ));
    }
    if positive.is_empty() {
        return empty(ctx, common.title.as_deref(), "Pie", "No positive totals");
    }
    let keep = common
        .limit
        .map_or(o.others_after, |l| l.min(o.others_after));
    let mut slices = fold(positive, keep, true, |s| s.total);
    // Largest first, so the largest slices get the palette's colours and
    // only "(other)" is the grey tail — not whichever rows came last in the
    // table (a 20-row table put its biggest slice in grey).
    for (i, s) in slices.iter_mut().enumerate() {
        s.color = if s.name == OTHER {
            "ot".to_string()
        } else {
            theme::slot_fill(i)
        };
    }
    Frame::apply_colors(&mut slices, &common.colors);
    let total = sum(&slices.iter().map(|s| s.total).collect::<Vec<_>>());
    let shares: Vec<String> = slices.iter().map(|s| share(s.total, total)).collect();

    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let top = heading(&mut c, common.title.as_deref());
    let h = height(common.height, ctx, 240.0);
    let items: Vec<LegendItem> = slices
        .iter()
        .zip(&shares)
        .map(|(s, pct)| LegendItem {
            // Cut the name, never the share.
            label: format!("{} {pct}", metrics::truncate(&s.label, super::SMALL, 150.0)),
            color: s.color.clone(),
            line: false,
        })
        .collect();
    let place = legend_place(common.legend, slices.len());
    let chart_h = h - top - PAD;
    // Beside the pie when there's room, else under it.
    let (right_w, _) = legend_size(&items, w, true);
    let beside = place.is_some()
        && (place == Some(Legend::Right) || w - 2.0 * PAD - right_w - 24.0 >= chart_h);
    let (legend_w, legend_h) = match place {
        Some(_) if beside => (right_w, 0.0),
        Some(_) => legend_size(&items, w - 2.0 * PAD, false),
        None => (0.0, 0.0),
    };
    let diameter = if beside {
        chart_h.min(w - 2.0 * PAD - legend_w - 24.0)
    } else {
        (chart_h - legend_h - 8.0).min(w - 2.0 * PAD)
    }
    .max(40.0);
    let r = diameter / 2.0;
    let inner = if o.donut { r * 0.6 } else { 0.0 };
    let (cx, cy) = (PAD + r, top + r);
    c.height = h.max(top + diameter + PAD + if beside { 0.0 } else { legend_h + 8.0 });

    let mut angle = -FRAC_PI_2;
    for (s, pct) in slices.iter().zip(&shares) {
        let sweep = if total.is_zero() {
            0.0
        } else {
            px(s.total) / px(total) * TAU
        };
        let text = frame.fmt.exact(s.total);
        let plain = Fmt::plain(s.total);
        // The tooltip names the slice: "rs: 472,067 lines (50%)".
        let label = format!("{}: {text} ({pct})", s.label);
        let aria = format!("{}: {text}, {pct}", s.label);
        c.open_mark(&Mark {
            series: &s.name,
            x: "total",
            value: &plain,
            label: &label,
            aria: &aria,
        });
        let d = if slices.len() == 1 {
            ring(cx, cy, r, inner)
        } else {
            slice(cx, cy, r, inner, angle, angle + sweep)
        };
        c.path(
            &d,
            &format!("{} l-sf", s.color),
            r#" stroke-width="2" stroke-linejoin="round" fill-rule="evenodd""#,
        );
        c.close_mark();
        angle += sweep;
    }
    if o.donut {
        let text = frame.fmt.exact(total);
        let size = (inner * 2.0 / (text.chars().count().max(4) as f64 * 0.62)).clamp(11.0, 20.0);
        c.text(cx, cy + 2.0, &text, Anchor::Middle, Font::bold(size), "tx");
        c.text(
            cx,
            cy + 2.0 + size,
            "Total",
            Anchor::Middle,
            Font::plain(BODY - 1.0),
            "tm",
        );
    }
    if place.is_some() {
        if beside {
            let ly = cy - items.len() as f64 * 9.0;
            draw_legend(&mut c, &items, cx + r + 24.0, ly.max(top), legend_w, true);
        } else {
            draw_legend(
                &mut c,
                &items,
                PAD,
                top + diameter + 8.0,
                w - 2.0 * PAD,
                false,
            );
        }
    }
    let parts: Vec<String> = slices
        .iter()
        .zip(&shares)
        .map(|(s, pct)| format!("{} {pct}", s.label))
        .collect();
    let what = if o.donut { "Donut chart" } else { "Pie chart" };
    Drawn {
        canvas: Some(c),
        figure: Err(no_figure(KindId::Pie)),
        chart: Some(Chart {
            legend: place,
            ..Chart::of_rows(
                Shape::Pie { donut: o.donut },
                &frame,
                &slices,
                slices.iter().map(|s| s.total).collect(),
                common,
            )
        }),
        html: None,
        title: chart_title(common.title.as_deref(), || "Share of total".to_string()),
        alt: format!(
            "{what} totalling {}: {}.",
            frame.fmt.exact(total),
            parts.join(", ")
        ),
    }
}

/// `part ÷ whole` as a whole percent (one decimal under 1%), exact.
fn share(part: Dec, whole: Dec) -> String {
    if whole.is_zero() {
        return "0%".to_string();
    }
    match percentage(part, whole) {
        // Half away from zero, as people round a share they read.
        Some(p) if p < Dec::new(1, 0) => format!("{}%", Fmt::plain(p.rounded(1).unwrap_or(p))),
        Some(p) => format!("{}%", Fmt::plain(p.rounded(0).unwrap_or(p))),
        None => "?%".to_string(),
    }
}

fn polar(cx: f64, cy: f64, r: f64, a: f64) -> (f64, f64) {
    (cx + r * a.cos(), cy + r * a.sin())
}

/// A slice from angle `a0` to `a1` (clockwise from 12 o'clock at -π/2).
fn slice(cx: f64, cy: f64, r: f64, inner: f64, a0: f64, a1: f64) -> String {
    let large = u8::from(a1 - a0 > std::f64::consts::PI);
    let (x0, y0) = polar(cx, cy, r, a0);
    let (x1, y1) = polar(cx, cy, r, a1);
    if inner <= 0.0 {
        return format!(
            "M{} {}L{} {}A{} {} 0 {large} 1 {} {}Z",
            n(cx),
            n(cy),
            n(x0),
            n(y0),
            n(r),
            n(r),
            n(x1),
            n(y1)
        );
    }
    let (ix1, iy1) = polar(cx, cy, inner, a1);
    let (ix0, iy0) = polar(cx, cy, inner, a0);
    format!(
        "M{} {}A{} {} 0 {large} 1 {} {}L{} {}A{} {} 0 {large} 0 {} {}Z",
        n(x0),
        n(y0),
        n(r),
        n(r),
        n(x1),
        n(y1),
        n(ix1),
        n(iy1),
        n(inner),
        n(inner),
        n(ix0),
        n(iy0)
    )
}

/// A whole circle (one slice), or a ring for a donut (even-odd fill).
fn ring(cx: f64, cy: f64, r: f64, inner: f64) -> String {
    let circle = |rad: f64| {
        format!(
            "M{} {}A{} {} 0 1 1 {} {}A{} {} 0 1 1 {} {}Z",
            n(cx - rad),
            n(cy),
            n(rad),
            n(rad),
            n(cx + rad),
            n(cy),
            n(rad),
            n(rad),
            n(cx - rad),
            n(cy)
        )
    };
    if inner > 0.0 {
        format!("{}{}", circle(r), circle(inner))
    } else {
        circle(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_round_to_whole_percent_and_keep_small_ones() {
        assert_eq!(share(Dec::new(1, 0), Dec::new(3, 0)), "33%");
        assert_eq!(share(Dec::new(1, 0), Dec::new(400, 0)), "0.3%");
        assert_eq!(share(Dec::new(1, 0), Dec::zero()), "0%");
    }
}
