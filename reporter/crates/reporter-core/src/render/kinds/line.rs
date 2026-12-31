//! `Line`: periods × rows as 2px lines, with an optional 10% `area` wash,
//! `cumulative` running totals, `points` (8px dots with a surface ring) and
//! a dashed `goal-line`. Ends are labelled with their value while they
//! don't collide (dataviz: never stack end labels; the legend carries the
//! rest). Register-style tables (readings on dates) are placed by date.

use ledgeline_core::Dec;

use super::super::chart::{Chart, Shape};
use super::super::data::{Fmt, Frame, Grain, add, px};
use super::super::metrics;
use super::super::options::{Common, Labels, Legend, LineOptions};
use super::super::scale::{Linear, axis_places, ticks};
use super::super::svg::{Anchor, Canvas, Font, Mark, n};
use super::super::{Drawn, RenderContext, figure, theme};
use super::bars::{chart_series, highest};
use super::{
    LegendItem, PAD, SMALL, chart_title, draw_legend, empty, heading, height, legend_place,
    legend_size, name_list, tick_label_width, x_categories, y_grid,
};
use crate::Warning;
use crate::table::DataTable;

/// The closest two end labels may sit, in px.
const LABEL_GAP: f64 = 14.0;

pub(super) fn draw(
    table: &DataTable,
    o: &LineOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let mut frame = Frame::build(table, common, warnings);
    if frame.is_empty() || frame.series.is_empty() {
        return empty(ctx, common.title.as_deref(), "Line", "No data");
    }
    // A line needs two points: one period would draw a lone dot that reads
    // as a broken chart (a source without -M, or dates too narrow). Say so,
    // as Calendar does for daily data. (A Bar with one period is fine: a bar
    // per row.)
    if frame.points.len() < 2 {
        let (message, fix) = if frame.grain == Grain::Dated {
            (
                "Needs two or more dated rows",
                "Line needs two or more rows to draw a line: widen the dates",
            )
        } else {
            (
                "Needs two or more periods (add -M, -W or -D)",
                "Line needs two or more periods: add -M, -W or -D to the source, or widen the dates",
            )
        };
        warnings.push(Warning::new(None, fix));
        return Drawn {
            figure: Err("A line needs two or more points, and there is only one.".to_string()),
            ..empty(ctx, common.title.as_deref(), "Line", message)
        };
    }
    // In the year's first month there is only one to draw, which is no line:
    // then the periods to come stay.
    let mut so_far = frame.clone();
    so_far.drop_empty_ahead(ctx.today());
    if so_far.points.len() >= 2 {
        frame = so_far;
    }
    let mut series = chart_series(&frame, common);
    if o.cumulative {
        for s in &mut series {
            let mut running = Dec::zero();
            for v in &mut s.values {
                running = add(running, *v);
                *v = running;
            }
        }
    }
    let count = frame.points.len();
    let k = series.len();
    let goal = o.goal_line.map(px);

    // The value domain: data-driven for levels (weight 181–185), from zero
    // when the data sits near it.
    let all = series.iter().flat_map(|s| s.values.iter().map(|v| px(*v)));
    let (mut lo, mut hi) = all.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
        (l.min(v), h.max(v))
    });
    if let Some(g) = goal {
        lo = lo.min(g);
        hi = hi.max(g);
    }
    if lo >= 0.0 && lo <= hi * 0.5 {
        lo = 0.0;
    }
    if hi <= 0.0 && hi >= lo * 0.5 {
        hi = 0.0;
    }

    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let top = heading(&mut c, common.title.as_deref());
    let place = legend_place(common.legend, k);
    let items: Vec<LegendItem> = series.iter().map(|s| LegendItem::of(s, !o.area)).collect();
    let right = place == Some(Legend::Right);
    let (legend_w, legend_h) = match place {
        Some(_) => legend_size(&items, w - 2.0 * PAD, right),
        None => (0.0, 0.0),
    };
    let total_h = height(common.height, ctx, 260.0);
    let bottom_reserve = if right || place.is_none() {
        0.0
    } else {
        legend_h + 8.0
    };
    let plot_top = top + 8.0;
    let plot_bottom = total_h - PAD - bottom_reserve - 22.0;
    let target = (((plot_bottom - plot_top) / 48.0).floor() as usize).clamp(2, 8);
    let t = ticks(lo, hi, target);
    let y = Linear::new((t.min, t.max), (plot_bottom, plot_top));
    let x0 = PAD + tick_label_width(&t, &frame.fmt) + 8.0;

    // End labels: the value at each line's end, kept only where they don't
    // collide.
    let show_ends = common.labels != Labels::Off && k <= 4;
    let ends: Vec<Option<String>> = series
        .iter()
        .map(|s| {
            show_ends.then(|| {
                let value = frame.fmt.exact(s.last());
                if k > 1 {
                    format!("{} {value}", metrics::truncate(&s.label, SMALL, 80.0))
                } else {
                    value
                }
            })
        })
        .collect();
    let ends = drop_colliding(
        ends,
        &series
            .iter()
            .map(|s| y.at(px(s.last())))
            .collect::<Vec<_>>(),
    );
    let end_w = ends
        .iter()
        .flatten()
        .map(|t| metrics::width(t, SMALL))
        .fold(0.0, f64::max);
    let right_reserve =
        if right { legend_w + 16.0 } else { 0.0 } + if end_w > 0.0 { end_w + 10.0 } else { 0.0 };
    let x1 = (w - PAD - right_reserve).max(x0 + 40.0);
    c.height = total_h;

    // x positions: by date for readings, else evenly.
    let days: Option<Vec<f64>> = (frame.grain == Grain::Dated)
        .then(|| {
            frame
                .points
                .iter()
                .map(|p| p.start.map(|d| d.0 as f64))
                .collect()
        })
        .flatten();
    // Inset by half a period (at most 24px) so the first and last labels
    // stay clear of the value axis and the edge.
    let inset = ((x1 - x0) / count as f64 / 2.0).min(24.0);
    let (ix0, ix1) = (x0 + inset, x1 - inset);
    let xs: Vec<f64> = match (&days, count) {
        (_, 1) => vec![f64::midpoint(x0, x1)],
        (Some(days), _) => {
            let scale = Linear::new((days[0], days[days.len() - 1]), (ix0, ix1));
            days.iter().map(|d| scale.at(*d)).collect()
        }
        (None, _) => {
            let scale = Linear::new((0.0, (count - 1) as f64), (ix0, ix1));
            (0..count).map(|i| scale.at(i as f64)).collect()
        }
    };

    y_grid(&mut c, &t, &y, x0, x1, &frame.fmt);
    let baseline = y.at(if t.min <= 0.0 && t.max >= 0.0 {
        0.0
    } else {
        t.min
    });

    // Areas first (a 10% wash), then lines, then dots.
    if o.area {
        c.open_hidden();
        for s in &series {
            let mut d = format!("M{} {}", n(xs[0]), n(baseline));
            for (i, v) in s.values.iter().enumerate() {
                d.push_str(&format!("L{} {}", n(xs[i]), n(y.at(px(*v)))));
            }
            d.push_str(&format!("L{} {}Z", n(xs[count - 1]), n(baseline)));
            c.path(&d, &s.color, r#" fill-opacity=".1""#);
        }
        c.close();
    }
    c.open_hidden();
    for s in &series {
        if count < 2 {
            continue;
        }
        let d: String = s
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                format!(
                    "{}{} {}",
                    if i == 0 { "M" } else { "L" },
                    n(xs[i]),
                    n(y.at(px(*v)))
                )
            })
            .collect();
        c.path(
            &d,
            &theme::stroke_of(&s.color),
            r#" fill="none" stroke-width="2" stroke-linejoin="round" stroke-linecap="round""#,
        );
    }
    c.close();
    let dots = o.points || count == 1;
    let hit_r = if count > 1 {
        ((ix1 - ix0) / (count - 1) as f64 / 2.0).clamp(4.0, 12.0)
    } else {
        12.0
    };
    for s in &series {
        for (i, v) in s.values.iter().enumerate() {
            let point = &frame.points[i];
            let text = frame.fmt.exact(*v);
            let plain = Fmt::plain(*v);
            let aria = if k > 1 {
                format!("{}, {}: {text}", point.label, s.label)
            } else {
                format!("{}: {text}", point.label)
            };
            // The tooltip names the series as the legend does: "Mar 2026, food: $120".
            let tip = if s.label.is_empty() {
                format!("{}: {text}", point.label)
            } else {
                format!("{}, {}: {text}", point.label, s.label)
            };
            c.open_mark(&Mark {
                series: &s.name,
                x: &point.key,
                value: &plain,
                label: &tip,
                aria: &aria,
            });
            let py = y.at(px(*v));
            c.hit_circle(xs[i], py, hit_r);
            if dots {
                c.circle(xs[i], py, 4.0, &s.color, true);
            }
            c.close_mark();
        }
    }

    // End labels.
    c.open_hidden();
    for (s, label) in series.iter().zip(&ends) {
        if let Some(label) = label {
            c.text(
                x1 + 8.0,
                y.at(px(s.last())) + 4.0,
                label,
                Anchor::Start,
                Font::num(SMALL),
                "tm",
            );
        }
    }
    c.close();

    let ticks_text: Vec<String> = frame.points.iter().map(|p| p.tick.clone()).collect();
    x_categories(&mut c, &ticks_text, &xs, plot_bottom + 16.0, x1 - x0);

    let goal_label = o.goal_line.map(|g| format!("goal {}", frame.fmt.exact(g)));
    if let (Some(g), Some(label)) = (goal, &goal_label) {
        let at = y.at(g);
        c.open_hidden();
        c.dashed(x0, at, x1, at, "l-tx", 1.5);
        c.text(x1, at - 5.0, label, Anchor::End, Font::num(SMALL), "tx");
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
        (Some(a), Some(b)) if count > 1 => format!(", {} to {}", a.label, b.label),
        (Some(a), _) => format!(", {}", a.label),
        _ => String::new(),
    };
    let latest = series
        .iter()
        .map(|s| format!("{} {}", s.label, frame.fmt.exact(s.last())))
        .collect::<Vec<_>>()
        .join(", ");
    let extreme = highest(&frame, &series)
        .map(|h| format!("; {h}"))
        .unwrap_or_default();
    let what = if o.cumulative {
        "Cumulative line chart"
    } else {
        "Line chart"
    };
    let shown = figure::Line {
        points: figure::points(&frame),
        series: figure::series(&series, &frame.fmt),
        ticks: figure::axis(&t, &frame.fmt),
        area: o.area,
        goal_line: figure::goal_line(goal, goal_label.as_ref()),
    };
    let chart = Chart {
        goal: o.goal_line.zip(goal_label.clone()),
        legend: place,
        end_labels: show_ends && k == 1,
        axis_places: axis_places(t.step),
        ..Chart::of_periods(Shape::Lines { area: o.area, dots }, &frame, &series, common)
    };
    let goal_alt = goal_label.map(|g| format!("; {g}")).unwrap_or_default();
    Drawn {
        canvas: Some(c),
        figure: Ok(figure::Shape::Line(shown)),
        chart: Some(chart),
        html: None,
        title: chart_title(common.title.as_deref(), || name_list(&series)),
        alt: format!(
            "{what} of {}{span}; latest {latest}{extreme}{goal_alt}.",
            name_list(&series)
        ),
    }
}

/// Keep end labels that sit at least [`LABEL_GAP`] from every kept one,
/// earlier series first.
fn drop_colliding(labels: Vec<Option<String>>, ys: &[f64]) -> Vec<Option<String>> {
    let mut kept: Vec<f64> = Vec::new();
    labels
        .into_iter()
        .zip(ys)
        .map(|(label, &y)| {
            let label = label?;
            if kept.iter().any(|k| (k - y).abs() < LABEL_GAP) {
                None
            } else {
                kept.push(y);
                Some(label)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliding_end_labels_drop_the_later_one() {
        let labels = vec![
            Some("a".to_string()),
            Some("b".to_string()),
            Some("c".to_string()),
        ];
        let kept = drop_colliding(labels, &[100.0, 108.0, 140.0]);
        assert_eq!(
            kept,
            vec![Some("a".to_string()), None, Some("c".to_string())]
        );
    }
}
