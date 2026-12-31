//! `Top`: rows ranked by size as horizontal bars, one hue (dataviz: ranked
//! bars are one series), the value at each bar's tip, and an optional
//! "(other)" bar in the muted tail colour. The rows of a `register` or an
//! `aregister` are its transactions.

use super::super::chart::{Chart, Shape};
use super::super::data::{Fmt, Frame, OTHER, fold, px};
use super::super::metrics;
use super::super::options::{ColorChoice, Common, TopOptions};
use super::super::scale::Linear;
use super::super::svg::{Anchor, Canvas, Font, Mark, bar_path};
use super::super::{Drawn, RenderContext, figure, theme};
use super::{BODY, PAD, chart_title, empty, heading, name_list};
use crate::Warning;
use crate::table::DataTable;

const ROW: f64 = 28.0;
const BAR: f64 = 16.0;

pub(super) fn draw(
    table: &DataTable,
    o: TopOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let mut frame = Frame::build(table, common, warnings);
    if let Some(transactions) = frame.transactions(table, common) {
        frame.series = transactions;
    }
    if frame.series.is_empty() {
        return empty(ctx, common.title.as_deref(), "Top", "No rows");
    }
    if o.by_last {
        frame.drop_empty_ahead(ctx.today());
    }
    let count = common.limit.map_or(o.count, |l| l.min(o.count));
    let rank = |s: &super::super::data::Series| if o.by_last { s.last() } else { s.total };
    let mut rows = if o.others {
        fold(frame.series.clone(), count, true, rank)
    } else {
        let mut all = fold(frame.series.clone(), usize::MAX, true, rank);
        all.truncate(count);
        all
    };
    let color = match common.colors.first() {
        Some(ColorChoice::Slot(i)) => theme::slot_fill(*i),
        Some(ColorChoice::Named(name)) => (*name).to_string(),
        None => "c1".to_string(),
    };
    for r in &mut rows {
        r.color = if r.name == OTHER {
            "ot".to_string()
        } else {
            color.clone()
        };
    }
    let values: Vec<_> = rows.iter().map(rank).collect();
    let texts: Vec<String> = values.iter().map(|v| frame.fmt.exact(*v)).collect();
    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let top = heading(&mut c, common.title.as_deref());
    let label_w = rows
        .iter()
        .map(|r| metrics::width(&r.label, BODY))
        .fold(0.0, f64::max)
        .min(w * 0.4);
    let value_w = texts
        .iter()
        .map(|t| metrics::width(t, BODY))
        .fold(0.0, f64::max);
    let (x0, x1) = (PAD + label_w + 10.0, w - PAD - value_w - 8.0);
    let lo = values.iter().map(|v| px(*v)).fold(0.0, f64::min);
    let hi = values.iter().map(|v| px(*v)).fold(0.0, f64::max);
    let scale = Linear::new((lo, hi), (x0, x1.max(x0 + 1.0)));
    let zero = scale.at(0.0);
    for (i, row) in rows.iter().enumerate() {
        let y = top + i as f64 * ROW;
        let mid = y + ROW / 2.0;
        let label = metrics::truncate(&row.label, BODY, label_w);
        let plain = Fmt::plain(values[i]);
        let aria = format!("{}: {}", row.label, texts[i]);
        c.open_mark(&Mark {
            series: &row.name,
            x: if o.by_last { "last" } else { "total" },
            value: &plain,
            label: &texts[i],
            aria: &aria,
        });
        c.hit_rect(PAD / 2.0, y, w - PAD, ROW);
        c.text(
            PAD,
            mid + 4.0,
            &label,
            Anchor::Start,
            Font::plain(BODY),
            "tx",
        );
        let end = scale.at(px(values[i]));
        if (end - zero).abs() >= 0.5 {
            c.path(
                &bar_path(mid - BAR / 2.0, mid + BAR / 2.0, zero, end, 4.0, false),
                &row.color,
                "",
            );
        }
        let (tx, anchor) = if end >= zero {
            (end.max(zero) + 6.0, Anchor::Start)
        } else {
            (end - 6.0, Anchor::End)
        };
        // A negative bar's value goes left of it, unless that would cross
        // the labels; then it sits right of the baseline.
        let (tx, anchor) =
            if anchor == Anchor::End && tx - metrics::width(&texts[i], BODY) < x0 - 6.0 {
                (zero + 6.0, Anchor::Start)
            } else {
                (tx, anchor)
            };
        c.text(tx, mid + 4.0, &texts[i], anchor, Font::num(BODY), "tm");
        c.close_mark();
    }
    if lo < 0.0 {
        c.open_hidden();
        c.line(zero, top, zero, top + rows.len() as f64 * ROW, "l-ax", 1.0);
        c.close();
    }
    c.height = top + rows.len() as f64 * ROW + PAD;
    let largest = hi.max(-lo);
    let shown = rows
        .iter()
        .zip(values.iter().zip(&texts))
        .map(|(row, (value, text))| figure::TopRow {
            label: row.label.clone(),
            value: text.clone(),
            share: figure::share(px(*value).abs(), largest).unwrap_or(0.0),
            color: figure::color(&row.color),
        })
        .collect();
    let lead = rows
        .first()
        .map(|r| format!("; largest {} at {}", r.label, texts[0]))
        .unwrap_or_default();
    let by = if o.by_last { "latest period" } else { "total" };
    Drawn {
        canvas: Some(c),
        figure: Ok(figure::Shape::Top { rows: shown }),
        chart: Some(Chart {
            labels: true,
            ..Chart::of_rows(Shape::Ranked, &frame, &rows, values, common)
        }),
        html: None,
        title: chart_title(common.title.as_deref(), || {
            format!("Top {} by {by}", rows.len())
        }),
        alt: format!("Top {} by {by}: {}{lead}.", rows.len(), name_list(&rows)),
    }
}
