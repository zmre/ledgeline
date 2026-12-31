//! `Bar`: periods × rows as columns (or bars with `horizontal`), grouped or
//! `stacked`, with an optional dashed `goal-line`.
//!
//! Dataviz marks: at most 24px thick, 4px rounded at the data end and square
//! at the baseline, a 2px gap between touching bars and between stacked
//! segments (only a stack's outermost segment is rounded), hairline grid,
//! one value axis, a legend for two or more series.

use ledgeline_core::Dec;

use super::super::chart::{Chart, Shape};
use super::super::data::{Fmt, Frame, OTHER, Series, add, fold, px};
use super::super::metrics;
use super::super::options::{BarOptions, Common, Labels, Legend};
use super::super::scale::{Linear, axis_places, ticks};
use super::super::svg::{Anchor, Canvas, Font, Mark, bar_path};
use super::super::{Drawn, RenderContext, figure, theme};
use super::{
    LegendItem, PAD, SMALL, chart_title, draw_legend, empty, heading, height, legend_place,
    legend_size, name_list, tick_label_width, x_categories, x_grid, y_grid,
};
use crate::Warning;
use crate::table::DataTable;

/// The most series a chart shows before folding the rest into "(other)".
pub(super) const DEFAULT_SERIES: usize = 8;
/// The thickest a bar may be.
const MAX_BAR: f64 = 24.0;
/// The gap between touching bars and stacked segments.
const GAP: f64 = 2.0;

/// The series a multi-series chart shows: the `limit=` (or eight) largest
/// by `|total|`, in table order, the rest folded into "(other)"; each kept
/// series takes the next palette slot in the order shown and only
/// "(other)" is grey; then `colors=`.
///
/// The slots follow what is drawn, not the series' place in the whole
/// table: with 20 rows the frame gives rows 15–20 the grey tail colour, and
/// a big row there kept its grey after the fold (the pie had the same bug).
/// Shown order, not size order, so the legend reads c1, c2, c3… down the
/// table, and a chart that folds nothing keeps the colours it always had.
pub(super) fn chart_series(frame: &Frame, common: &Common) -> Vec<Series> {
    let keep = common
        .limit
        .unwrap_or(DEFAULT_SERIES)
        .clamp(1, theme::SLOTS - 1);
    let mut series = fold(frame.series.clone(), keep, false, |s| s.total);
    for (i, s) in series.iter_mut().enumerate() {
        s.color = if s.name == OTHER {
            "ot".to_string()
        } else {
            theme::slot_fill(i)
        };
    }
    Frame::apply_colors(&mut series, &common.colors);
    series
}

/// The largest value and where it is, for alt text.
pub(super) fn highest(frame: &Frame, series: &[Series]) -> Option<String> {
    let (s, i, v) = series
        .iter()
        .flat_map(|s| s.values.iter().enumerate().map(move |(i, v)| (s, i, *v)))
        .max_by(|a, b| a.2.cmp(&b.2))?;
    Some(format!(
        "highest {}{}, {}",
        if series.len() > 1 {
            format!("{}, ", s.label)
        } else {
            String::new()
        },
        frame.points[i].label,
        frame.fmt.exact(v)
    ))
}

/// One drawn segment, before marks are written.
struct Segment<'a> {
    series: &'a Series,
    point: usize,
    value: Dec,
    /// Cross-axis extent.
    c0: f64,
    c1: f64,
    /// Value-axis extent (pixels): base → end.
    base: f64,
    end: f64,
    /// Round the data end.
    round: bool,
}

pub(super) fn draw(
    table: &DataTable,
    o: &BarOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let frame = Frame::build(table, common, warnings);
    if frame.is_empty() || frame.series.is_empty() {
        return empty(ctx, common.title.as_deref(), "Bar", "No data");
    }
    let series = chart_series(&frame, common);
    let n = frame.points.len();
    let k = series.len();
    let stacked = o.stacked && k > 1;
    let goal = o.goal_line.map(px);

    // The value domain.
    let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
    for i in 0..n {
        if stacked {
            let (pos, neg) = series.iter().fold((0.0, 0.0), |(p, q), s| {
                let v = px(s.values[i]);
                if v >= 0.0 { (p + v, q) } else { (p, q + v) }
            });
            hi = hi.max(pos);
            lo = lo.min(neg);
        } else {
            for s in &series {
                hi = hi.max(px(s.values[i]));
                lo = lo.min(px(s.values[i]));
            }
        }
    }
    if let Some(g) = goal {
        hi = hi.max(g);
        lo = lo.min(g);
    }

    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let top = heading(&mut c, common.title.as_deref());
    let place = legend_place(common.legend, k);
    let items: Vec<LegendItem> = series.iter().map(|s| LegendItem::of(s, false)).collect();
    let right = place == Some(Legend::Right);
    let (legend_w, legend_h) = match place {
        Some(_) => legend_size(&items, w - 2.0 * PAD, right),
        None => (0.0, 0.0),
    };
    let right_reserve = if right { legend_w + 16.0 } else { 0.0 };
    let bottom_reserve = if right || place.is_none() {
        0.0
    } else {
        legend_h + 8.0
    };
    let goal_label = o.goal_line.map(|g| format!("goal {}", frame.fmt.exact(g)));

    let tip_size = SMALL;
    let total_h;
    let horizontal = o.horizontal;
    let tick_target;
    let (cat_lo, cat_hi, val_lo, val_hi);
    if horizontal {
        let ticks_guess = ticks(lo, hi, 5);
        let cat_label_w = frame
            .points
            .iter()
            .map(|p| metrics::width(&p.tick, SMALL))
            .fold(0.0, f64::max)
            .min(w * 0.3);
        let band = if stacked {
            28.0
        } else {
            (k as f64 * 14.0 + 10.0).max(24.0)
        };
        let plot_h = band * n as f64;
        total_h = common
            .height
            .map_or(top + plot_h + 24.0 + bottom_reserve + PAD, |h| {
                height(Some(h), ctx, 0.0)
            });
        cat_lo = top;
        cat_hi = total_h - PAD - bottom_reserve - 24.0;
        // Value labels at the bar tips need room on the right.
        let tip_room = if common.labels == Labels::Off {
            8.0
        } else {
            metrics::width(
                &frame.fmt.tick(ticks_guess.max, ticks_guess.step, true),
                tip_size,
            ) + 10.0
        };
        val_lo = PAD + cat_label_w + 10.0;
        val_hi = w - PAD - right_reserve - tip_room;
        tick_target = (((val_hi - val_lo) / 90.0).floor() as usize).clamp(2, 8);
    } else {
        total_h = height(common.height, ctx, 280.0);
        let plot_bottom = total_h - PAD - bottom_reserve - 22.0;
        let plot_top = top + 14.0;
        tick_target = (((plot_bottom - plot_top) / 48.0).floor() as usize).clamp(2, 8);
        let t = ticks(lo, hi, tick_target);
        let axis_w = tick_label_width(&t, &frame.fmt) + 8.0;
        cat_lo = PAD + axis_w;
        cat_hi = w - PAD - right_reserve;
        val_lo = plot_bottom;
        val_hi = plot_top;
    }
    let t = ticks(lo, hi, tick_target);
    let vscale = Linear::new((t.min, t.max), (val_lo, val_hi));
    let band = (cat_hi - cat_lo) / n as f64;
    let center = |i: usize| cat_lo + band * (i as f64 + 0.5);
    c.height = total_h;

    // Grid first, so every mark sits on it.
    if horizontal {
        x_grid(&mut c, &t, &vscale, cat_lo, cat_hi, &frame.fmt);
    } else {
        y_grid(&mut c, &t, &vscale, cat_lo, cat_hi, &frame.fmt);
    }

    // Lay out the segments.
    let zero = vscale.at(0.0);
    let mut segments: Vec<Segment<'_>> = Vec::new();
    if stacked {
        let thick = (band * 0.6).clamp(1.0, MAX_BAR);
        for i in 0..n {
            let (c0, c1) = (center(i) - thick / 2.0, center(i) + thick / 2.0);
            for positive in [true, false] {
                let members: Vec<&Series> = series
                    .iter()
                    .filter(|s| {
                        let v = s.values[i];
                        !v.is_zero() && (v > Dec::zero()) == positive
                    })
                    .collect();
                let mut running = Dec::zero();
                for (j, s) in members.iter().enumerate() {
                    let base_v = running;
                    running = add(running, s.values[i]);
                    let outer = j + 1 == members.len();
                    let base = vscale.at(px(base_v));
                    let mut end = vscale.at(px(running));
                    // The surface gap: every inner segment stops 2px short.
                    if !outer && (end - base).abs() > GAP + 0.5 {
                        end -= GAP * (end - base).signum();
                    }
                    segments.push(Segment {
                        series: s,
                        point: i,
                        value: s.values[i],
                        c0,
                        c1,
                        base,
                        end,
                        round: outer,
                    });
                }
            }
        }
    } else {
        let group = band * 0.72;
        let thick = ((group - GAP * (k as f64 - 1.0)) / k as f64).clamp(1.0, MAX_BAR);
        let span = thick * k as f64 + GAP * (k as f64 - 1.0);
        for i in 0..n {
            let start = center(i) - span / 2.0;
            for (j, s) in series.iter().enumerate() {
                let c0 = start + j as f64 * (thick + GAP);
                segments.push(Segment {
                    series: s,
                    point: i,
                    value: s.values[i],
                    c0,
                    c1: c0 + thick,
                    base: zero,
                    end: vscale.at(px(s.values[i])),
                    round: true,
                });
            }
        }
    }

    // Marks.
    for seg in &segments {
        let point = &frame.points[seg.point];
        let text = frame.fmt.exact(seg.value);
        let plain = Fmt::plain(seg.value);
        let aria = if k > 1 {
            format!("{}, {}: {text}", point.label, seg.series.label)
        } else {
            format!("{}: {text}", point.label)
        };
        // The tooltip names the series as the legend does: "Mar 2026, food: $120".
        let tip = if seg.series.label.is_empty() {
            format!("{}: {text}", point.label)
        } else {
            format!("{}, {}: {text}", point.label, seg.series.label)
        };
        c.open_mark(&Mark {
            series: &seg.series.name,
            x: &point.key,
            value: &plain,
            label: &tip,
            aria: &aria,
        });
        let (h0, h1) = (seg.base.min(seg.end) - 1.0, seg.base.max(seg.end) + 1.0);
        if horizontal {
            c.hit_rect(h0, seg.c0 - 1.0, (h1 - h0).max(8.0), seg.c1 - seg.c0 + 2.0);
        } else {
            c.hit_rect(
                seg.c0 - 1.0,
                h0.min(seg.base - 8.0),
                seg.c1 - seg.c0 + 2.0,
                (h1 - h0).max(8.0),
            );
        }
        if (seg.end - seg.base).abs() >= 0.5 {
            let r = if seg.round { 4.0 } else { 0.0 };
            c.path(
                &bar_path(seg.c0, seg.c1, seg.base, seg.end, r, !horizontal),
                &seg.series.color,
                "",
            );
        }
        c.close_mark();
    }

    // Direct labels at the tips: selective by default (one series, a dozen
    // bars or fewer), every bar or stack total with `labels=yes`.
    let label_all = common.labels == Labels::On;
    let label_auto = common.labels == Labels::Auto && k == 1 && n <= 12;
    if label_all || label_auto {
        c.open_hidden();
        let tips: Vec<(usize, f64, Dec, f64)> = if stacked {
            (0..n)
                .map(|i| {
                    let total = series.iter().fold(Dec::zero(), |a, s| add(a, s.values[i]));
                    let end = vscale.at(px(total));
                    (i, center(i), total, end)
                })
                .collect()
        } else {
            segments
                .iter()
                .map(|s| (s.point, f64::midpoint(s.c0, s.c1), s.value, s.end))
                .collect()
        };
        // Each label is kept only where it overlaps no bar and no label
        // already placed (grouped bars are narrower than their values).
        let mut placed: Vec<(f64, f64, f64, f64)> = segments
            .iter()
            .map(|s| {
                let (v0, v1) = (s.base.min(s.end), s.base.max(s.end));
                if horizontal {
                    (v0, s.c0, v1, s.c1)
                } else {
                    (s.c0, v0, s.c1, v1)
                }
            })
            .collect();
        for (_, cross, value, end) in tips {
            let text = frame.fmt.exact(value);
            let tw = metrics::width(&text, tip_size);
            let negative = value < Dec::zero();
            let (x, y, anchor) = if horizontal {
                if negative {
                    (end - 4.0, cross + 4.0, Anchor::End)
                } else {
                    (end + 4.0, cross + 4.0, Anchor::Start)
                }
            } else if negative {
                (cross, end + 13.0, Anchor::Middle)
            } else {
                (cross, end - 5.0, Anchor::Middle)
            };
            let left = match anchor {
                Anchor::Start => x,
                Anchor::Middle => x - tw / 2.0,
                Anchor::End => x - tw,
            };
            let rect = (left - 2.0, y - tip_size, left + tw + 2.0, y + 2.0);
            let clash = placed
                .iter()
                .any(|p| rect.0 < p.2 && p.0 < rect.2 && rect.1 < p.3 && p.1 < rect.3);
            let inside = left >= 0.0 && left + tw <= w;
            if !clash && inside {
                placed.push(rect);
                c.text(x, y, &text, anchor, Font::num(tip_size), "tm");
            }
        }
        c.close();
    }

    // Category labels.
    let ticks_text: Vec<String> = frame.points.iter().map(|p| p.tick.clone()).collect();
    if horizontal {
        c.open_hidden();
        for (i, label) in ticks_text.iter().enumerate() {
            let label = metrics::truncate(label, SMALL, val_lo - PAD - 9.0);
            c.text(
                val_lo - 8.0,
                center(i) + 4.0,
                &label,
                Anchor::End,
                Font::num(SMALL),
                "tm",
            );
        }
        c.close();
    } else {
        let centers: Vec<f64> = (0..n).map(center).collect();
        x_categories(
            &mut c,
            &ticks_text,
            &centers,
            val_lo + 16.0,
            cat_hi - cat_lo,
        );
    }

    // The goal line: dashed, because it is a threshold, not a gridline.
    if let (Some(g), Some(label)) = (goal, &goal_label) {
        let at = vscale.at(g);
        c.open_hidden();
        if horizontal {
            c.dashed(at, cat_lo, at, cat_hi, "l-tx", 1.5);
            c.text(
                at,
                cat_lo - 3.0,
                label,
                Anchor::Middle,
                Font::num(SMALL),
                "tx",
            );
        } else {
            c.dashed(cat_lo, at, cat_hi, at, "l-tx", 1.5);
            c.text(cat_hi, at - 5.0, label, Anchor::End, Font::num(SMALL), "tx");
        }
        c.close();
    }

    if let Some(place) = place {
        if place == Legend::Right {
            draw_legend(&mut c, &items, w - PAD - legend_w, top, legend_w, true);
        } else {
            draw_legend(
                &mut c,
                &items,
                PAD,
                total_h - PAD - legend_h,
                w - 2.0 * PAD,
                false,
            );
        }
    }

    let span = match (frame.points.first(), frame.points.last()) {
        (Some(a), Some(b)) if n > 1 => format!(", {} to {}", a.label, b.label),
        (Some(a), _) => format!(", {}", a.label),
        _ => String::new(),
    };
    let shape = match (stacked, horizontal) {
        (true, _) => "Stacked bar chart",
        (false, true) => "Bar chart",
        (false, false) => "Column chart",
    };
    let extreme = highest(&frame, &series)
        .map(|h| format!("; {h}"))
        .unwrap_or_default();
    let shown = figure::Bar {
        points: figure::points(&frame),
        series: figure::series(&series, &frame.fmt),
        ticks: figure::axis(&t, &frame.fmt),
        stacked,
        horizontal,
        goal_line: figure::goal_line(goal, goal_label.as_ref()),
    };
    let chart = Chart {
        goal: o.goal_line.zip(goal_label.clone()),
        legend: place,
        labels: label_all || label_auto,
        axis_places: axis_places(t.step),
        ..Chart::of_periods(
            if horizontal {
                Shape::Bars { stacked }
            } else {
                Shape::Columns { stacked }
            },
            &frame,
            &series,
            common,
        )
    };
    let goal_alt = goal_label.map(|g| format!("; {g}")).unwrap_or_default();
    Drawn {
        canvas: Some(c),
        figure: Ok(figure::Shape::Bar(shown)),
        chart: Some(chart),
        html: None,
        title: chart_title(common.title.as_deref(), || name_list(&series)),
        alt: format!(
            "{shape} of {}{span}{extreme}{goal_alt}.",
            name_list(&series)
        ),
    }
}
