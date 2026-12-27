//! The figures (dataviz "stat tile"): `Value`, `ValueChange` and `Average`.
//! A label, one proportional-figure value, an optional sub-line, and a
//! meter, a delta or a range bar under it; `Value` adds a sparkline of the
//! latest twelve periods in the de-emphasis grey with the current one in
//! the accent.

use ledgeline_core::Dec;

use super::super::data::{Fmt, Frame, Grain, Series, abs, mean, px, sub, toward};
use super::super::dates::{Day, period_text};
use super::super::metrics;
use super::super::options::{
    AverageOptions, AverageRange, Better, ChangeOptions, Common, Compare, ShowChange, ValueOf,
    ValueOptions,
};
use super::super::scale::Linear;
use super::super::svg::{Anchor, Canvas, Font, Mark, n};
use super::super::{Drawn, RenderContext, figure as data};
use super::{BODY, PAD, SMALL, chart_title, empty};
use crate::Warning;
use crate::table::DataTable;

/// The big figure's size.
const HERO: f64 = 32.0;
/// The sparkline's box.
const SPARK_W: f64 = 112.0;
const SPARK_H: f64 = 34.0;

fn tile_width(ctx: &RenderContext) -> f64 {
    ctx.width_px().min(400.0)
}

/// The hero figure, shrunk (to 20px) and then truncated to fit `max`.
fn hero(c: &mut Canvas, x: f64, y: f64, text: &str, max: f64) {
    let mut size = HERO;
    while size > 20.0 && metrics::width_bold(text, size) > max {
        size -= 2.0;
    }
    let text = metrics::truncate(text, size * 1.07, max);
    c.text(x, y, &text, Anchor::Start, Font::bold(size), "tx");
}

/// A tile's label and value, wrapped in a mark covering the tile.
struct Figure<'a> {
    label: &'a str,
    value: String,
    mark: Mark<'a>,
}

/// Draw the label and hero figure; returns the y under the figure.
fn figure(c: &mut Canvas, top: f64, fig: &Figure<'_>, right_reserve: f64) -> f64 {
    let w = c.width;
    let label = metrics::truncate(fig.label, BODY, w - 2.0 * PAD - right_reserve);
    c.open_mark(&fig.mark);
    c.hit_rect(PAD / 2.0, top, w - PAD, 58.0);
    c.text(
        PAD,
        top + 14.0,
        &label,
        Anchor::Start,
        Font::plain(BODY),
        "tm",
    );
    hero(
        c,
        PAD,
        top + 50.0,
        &fig.value,
        w - 2.0 * PAD - right_reserve,
    );
    c.close_mark();
    top + 58.0
}

/// The latest twelve values as a sparkline in the top-right corner.
fn sparkline(c: &mut Canvas, top: f64, values: &[Dec]) {
    let tail = data::spark_tail(values);
    if tail.is_empty() {
        return;
    }
    let (lo, hi) = tail
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(px(*v)), hi.max(px(*v)))
        });
    let x0 = c.width - PAD - SPARK_W;
    let x = Linear::new((0.0, (tail.len() - 1) as f64), (x0, x0 + SPARK_W));
    let y = Linear::new((lo, hi), (top + 8.0 + SPARK_H, top + 8.0));
    let d: String = tail
        .iter()
        .enumerate()
        .map(|(i, v)| {
            format!(
                "{}{} {}",
                if i == 0 { "M" } else { "L" },
                n(x.at(i as f64)),
                n(y.at(px(*v)))
            )
        })
        .collect();
    c.open_hidden();
    c.path(
        &d,
        "l-ot",
        r#" fill="none" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round""#,
    );
    let last = tail.len() - 1;
    c.circle(x.at(last as f64), y.at(px(tail[last])), 3.0, "c1", true);
    c.close();
}

/// The direction to colour by: the option, else the account's tag.
pub(super) fn direction(
    option: Option<Better>,
    series: &Series,
    ctx: &RenderContext,
) -> Option<Better> {
    option.or_else(|| ctx.hint(&series.name).and_then(|h| h.better))
}

/// `part ÷ whole × 100`, whole percent, exact; `None` for a zero whole.
fn percent(part: Dec, whole: Dec, places: u32) -> Option<Dec> {
    if whole.is_zero() {
        return None;
    }
    let (ratio, _) = part.div(whole, 8).ok()?;
    let pct = ratio.mul(Dec::new(100, 0)).ok()?;
    Some(pct.rounded(places).unwrap_or(pct).normalized())
}

fn pct_text(p: Dec) -> String {
    format!("{}%", Fmt::plain(p))
}

/// `Value`: the latest period's total (or `of=`), with a meter toward
/// `goal=` (or the account's `target:`).
pub(super) fn value(
    table: &DataTable,
    o: &ValueOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let frame = Frame::build(table, common, warnings);
    if frame.is_empty() {
        return empty(ctx, common.title.as_deref(), "Value", "No data");
    }
    let s = frame.total_series();
    let (value, x_key, scope) = match o.of {
        ValueOf::Last => (
            s.last(),
            frame
                .points
                .last()
                .map(|p| p.key.clone())
                .unwrap_or_default(),
            frame.points.last().map(|p| p.label.clone()),
        ),
        ValueOf::First => (
            s.values.first().copied().unwrap_or_else(Dec::zero),
            frame
                .points
                .first()
                .map(|p| p.key.clone())
                .unwrap_or_default(),
            frame.points.first().map(|p| p.label.clone()),
        ),
        ValueOf::Total => (s.total, "total".to_string(), None),
        ValueOf::Average => (
            mean(&s.values).unwrap_or_else(Dec::zero),
            "average".to_string(),
            Some(format!("average per {}", frame.grain.unit().0)),
        ),
    };
    let goal = o.goal.or_else(|| ctx.hint(&s.name).and_then(|h| h.target));
    // A goal on the block is one to reach unless something says otherwise. A
    // level's `target:` is as likely below as above, so it gets no verdict
    // until the account says which way is good.
    let better = direction(o.better, &s, ctx).or(o.goal.map(|_| Better::Up));
    // The time the number covers, under it: the period shown (`Last`,
    // `First`) or the whole span (`Total`, `Average`). None for all time.
    let covered = match o.of {
        ValueOf::Last => frame.points.last().map(|p| (p.start, p.end)),
        ValueOf::First => frame.points.first().map(|p| (p.start, p.end)),
        ValueOf::Total | ValueOf::Average => match (frame.points.first(), frame.points.last()) {
            (Some(a), Some(b)) => Some((a.start, b.end)),
            _ => None,
        },
    };
    let today = ctx.today.as_deref().and_then(Day::parse);
    let period = covered.and_then(|(start, end)| period_text(start, end, today));
    let label_text = common.title.clone().unwrap_or_else(|| match &scope {
        // The period line says when; the label keeps "average per month".
        Some(scope) if frame.points.len() > 1 && (period.is_none() || o.of == ValueOf::Average) => {
            format!("{} · {scope}", s.label)
        }
        _ => s.label.clone(),
    });
    let formatted = frame.fmt.exact(value);
    let goal_text = goal.map(|g| {
        let share = percent(value, g, 0)
            .map(|p| format!("{} of ", pct_text(p)))
            .unwrap_or_default();
        format!("{share}{} goal", frame.fmt.exact(g))
    });
    let when = period
        .as_ref()
        .map(|p| format!(" ({p})"))
        .unwrap_or_default();
    let aria = match &goal_text {
        Some(g) => format!("{label_text}: {formatted}{when}, {g}"),
        None => format!("{label_text}: {formatted}{when}"),
    };
    let w = tile_width(ctx);
    let mut c = Canvas::new(w, 0.0);
    let top = PAD;
    let has_trend = o.of != ValueOf::Total && s.values.len() >= 3;
    let spark = has_trend && w >= 300.0;
    let value_plain = Fmt::plain(value);
    let mut y = figure(
        &mut c,
        top,
        &Figure {
            label: &label_text,
            value: formatted.clone(),
            mark: Mark {
                series: &s.name,
                x: &x_key,
                value: &value_plain,
                label: &formatted,
                aria: &aria,
            },
        },
        if spark { SPARK_W + PAD } else { 0.0 },
    );
    if spark {
        sparkline(&mut c, top, &s.values);
    }
    if let Some(period) = &period {
        let text = metrics::truncate(period, SMALL, w - 2.0 * PAD);
        c.text(
            PAD,
            y + 12.0,
            &text,
            Anchor::Start,
            Font::plain(SMALL),
            "tm",
        );
        y += 18.0;
    }
    let mut meter = None;
    if let (Some(g), Some(text)) = (goal, &goal_text) {
        c.text(PAD, y + 8.0, text, Anchor::Start, Font::num(BODY), "tm");
        let (fill, state) = better.map_or(("c1", None), |b| meter_state(value, g, b));
        let track_w = w - 2.0 * PAD;
        let share = if px(g) == 0.0 {
            1.0
        } else {
            (px(value) / px(g)).clamp(0.0, 1.0)
        };
        let ty = y + 18.0;
        c.open_hidden();
        c.rect(PAD, ty, track_w, 8.0, 4.0, "tr");
        if share > 0.0 {
            c.rect(PAD, ty, (track_w * share).max(8.0), 8.0, 4.0, fill);
        }
        c.close();
        if let Some(word) = state {
            c.text(w - PAD, y + 8.0, word, Anchor::End, Font::plain(BODY), "tm");
        }
        y = ty + 8.0;
        meter = Some(data::Meter {
            text: text.clone(),
            share: data::place(share),
            state,
            tone: data::Tone::of(fill),
        });
    }
    c.height = y + PAD;
    let shown = data::Value {
        label: label_text,
        value: formatted,
        period,
        goal: meter,
        spark: if has_trend {
            data::spark(&s.values)
        } else {
            Vec::new()
        },
        color: data::color("c1"),
    };
    Drawn {
        canvas: Some(c),
        figure: Ok(data::Shape::Value(shown)),
        html: None,
        title: chart_title(common.title.as_deref(), || s.label.clone()),
        alt: format!("{aria}."),
    }
}

/// A meter's fill and its word: accent toward the goal, then the status
/// the direction gives (dataviz: the fill carries severity).
pub(crate) fn meter_state(
    value: Dec,
    goal: Dec,
    better: Better,
) -> (&'static str, Option<&'static str>) {
    let (value, goal) = (toward(value, goal), toward(goal, goal));
    match better {
        Better::Up if value >= goal => ("good", Some("goal met")),
        Better::Up => ("c1", None),
        Better::Down if value > goal => ("bad", Some("over goal")),
        Better::Down => {
            // Amber from three quarters of the way, as Ledgeline's budgets.
            let three_quarters = goal.mul(Dec::new(75, 2)).unwrap_or(goal);
            if value >= three_quarters {
                ("warn", Some("near goal"))
            } else {
                ("c1", None)
            }
        }
    }
}

/// `ValueChange`: the latest period against the one before it (or a year
/// before), with a direction arrow coloured by `better=`.
pub(super) fn change(
    table: &DataTable,
    o: ChangeOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let frame = Frame::build(table, common, warnings);
    if frame.is_empty() {
        return empty(ctx, common.title.as_deref(), "ValueChange", "No data");
    }
    let s = frame.total_series();
    let last = frame.points.len() - 1;
    let current = s.values[last];
    let before = match o.compare {
        Compare::Previous => last.checked_sub(1),
        Compare::YearAgo => {
            let target = frame.points[last].start.map(|start| match frame.grain {
                // No week starts on the same date a year on: 52 weeks back.
                Grain::Week => start.plus(-364),
                _ => start.year_before(),
            });
            let found = target.and_then(|t| frame.points.iter().position(|p| p.start == Some(t)));
            if found.is_none() && frame.points.len() > 1 {
                warnings.push(Warning::new(
                    None,
                    "`compare=year-ago`: the table has no period a year before the last; widen the source's dates",
                ));
            }
            found
        }
    };
    if before.is_none() && frame.points.len() < 2 {
        warnings.push(Warning::new(
            None,
            "ValueChange needs two periods (add -D, -W, -M… or widen the dates)",
        ));
    }
    let better = direction(o.better, &s, ctx);
    let label_text = common.title.clone().unwrap_or_else(|| s.label.clone());
    let formatted = frame.fmt.exact(current);
    let w = tile_width(ctx);
    let mut c = Canvas::new(w, 0.0);
    let top = PAD;
    let delta = before.map(|b| (b, sub(current, s.values[b])));
    let delta_words = delta.map(|(b, d)| {
        let previous = s.values[b];
        let sign = if d > Dec::zero() { "+" } else { "" };
        let abs_text = format!("{sign}{}", frame.fmt.exact(d));
        let pct = percent(d, abs(previous), 1).map(|p| format!("{sign}{}", pct_text(p)));
        let text = match (o.show, pct) {
            (ShowChange::Abs, _) | (ShowChange::Both, None) => abs_text,
            (ShowChange::Pct, Some(p)) => p,
            (ShowChange::Pct, None) => abs_text,
            (ShowChange::Both, Some(p)) => format!("{abs_text} ({p})"),
        };
        let verdict = match (better, d.cmp(&Dec::zero())) {
            (_, std::cmp::Ordering::Equal) | (None, _) => None,
            (Some(Better::Up), std::cmp::Ordering::Greater)
            | (Some(Better::Down), std::cmp::Ordering::Less) => Some(true),
            _ => Some(false),
        };
        (text, frame.points[b].label.clone(), d, verdict)
    });
    let aria = match &delta_words {
        Some((text, vs, _, verdict)) => format!(
            "{label_text}: {formatted}, {text} vs {vs}{}",
            match verdict {
                Some(true) => ", better",
                Some(false) => ", worse",
                None => "",
            }
        ),
        None => format!("{label_text}: {formatted}"),
    };
    let x_key = frame.points[last].key.clone();
    let value_plain = Fmt::plain(current);
    let mut y = figure(
        &mut c,
        top,
        &Figure {
            label: &label_text,
            value: formatted.clone(),
            mark: Mark {
                series: &s.name,
                x: &x_key,
                value: &value_plain,
                label: &formatted,
                aria: &aria,
            },
        },
        0.0,
    );
    if let Some((text, vs, d, verdict)) = &delta_words {
        let class = match verdict {
            Some(true) => "good",
            Some(false) => "bad",
            None => "tm",
        };
        let ay = y + 8.0;
        c.open_hidden();
        match d.cmp(&Dec::zero()) {
            std::cmp::Ordering::Greater => {
                c.path(
                    &format!(
                        "M{} {}L{} {}L{} {}Z",
                        n(PAD),
                        n(ay + 4.0),
                        n(PAD + 10.0),
                        n(ay + 4.0),
                        n(PAD + 5.0),
                        n(ay - 5.0)
                    ),
                    class,
                    "",
                );
            }
            std::cmp::Ordering::Less => {
                c.path(
                    &format!(
                        "M{} {}L{} {}L{} {}Z",
                        n(PAD),
                        n(ay - 5.0),
                        n(PAD + 10.0),
                        n(ay - 5.0),
                        n(PAD + 5.0),
                        n(ay + 4.0)
                    ),
                    class,
                    "",
                );
            }
            std::cmp::Ordering::Equal => c.rect(PAD, ay - 1.5, 10.0, 3.0, 1.5, class),
        }
        c.close();
        let words = match verdict {
            Some(true) => format!("{text} vs {vs} · better"),
            Some(false) => format!("{text} vs {vs} · worse"),
            None => format!("{text} vs {vs}"),
        };
        let words = metrics::truncate(&words, BODY, w - 2.0 * PAD - 16.0);
        c.text(
            PAD + 16.0,
            ay + 4.0,
            &words,
            Anchor::Start,
            Font::num(BODY),
            "tm",
        );
        y = ay + 8.0;
    }
    c.height = y + PAD;
    let verdict = delta_words.as_ref().and_then(|(_, _, _, v)| *v);
    let shown = data::Change {
        label: label_text,
        value: formatted,
        delta: delta_words.as_ref().map(|(text, ..)| text.clone()),
        direction: match &delta_words {
            None => data::Direction::None,
            Some((_, _, d, _)) => match d.cmp(&Dec::zero()) {
                std::cmp::Ordering::Greater => data::Direction::Up,
                std::cmp::Ordering::Less => data::Direction::Down,
                std::cmp::Ordering::Equal => data::Direction::Flat,
            },
        },
        tone: match verdict {
            Some(true) => data::Tone::Good,
            Some(false) => data::Tone::Bad,
            None => data::Tone::None,
        },
        verdict: verdict.map(|good| if good { "better" } else { "worse" }),
        compared: delta_words.as_ref().map(|(_, vs, ..)| format!("vs {vs}")),
        period: period_text(
            frame.points[last].start,
            frame.points[last].end,
            ctx.today(),
        ),
        spark: data::spark(&s.values),
        color: data::color("c1"),
    };
    Drawn {
        canvas: Some(c),
        figure: Ok(data::Shape::Change(shown)),
        html: None,
        title: chart_title(common.title.as_deref(), || format!("{} change", s.label)),
        alt: format!("{aria}."),
    }
}

/// The `p`-tenths percentile of sorted `values` (linear between ranks,
/// "type 7"), exact.
fn percentile(sorted: &[Dec], tenths: u32) -> Option<Dec> {
    let last = sorted.len().checked_sub(1)?;
    let h = u32::try_from(last).ok()?.checked_mul(tenths)?;
    let (lo, rem) = (usize::try_from(h / 10).ok()?, h % 10);
    let base = sorted[lo];
    if rem == 0 || lo >= last {
        return Some(base);
    }
    let step = sub(sorted[lo + 1], base)
        .mul(Dec::new(i128::from(rem), 1))
        .ok()?;
    Some(super::super::data::add(base, step))
}

/// `Average`: the mean per period on a range bar from the lowest to the
/// highest period (or the 10th to 90th percentile), filled to the mean,
/// with each period a dot under it.
pub(super) fn average(
    table: &DataTable,
    o: AverageOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let mut frame = Frame::build(table, common, warnings);
    if frame.is_empty() {
        return empty(ctx, common.title.as_deref(), "Average", "No data");
    }
    if frame.points.len() < 2 {
        warnings.push(Warning::new(
            None,
            "Average needs several periods (add -D, -W or -M, or use a register)",
        ));
    }
    // The span asked for, whichever of its periods count.
    let period = match (frame.points.first(), frame.points.last()) {
        (Some(a), Some(b)) => period_text(a.start, b.end, ctx.today()),
        _ => None,
    };
    let mut s = frame.total_series();
    if o.skip_empty {
        let recorded: Vec<bool> = s.values.iter().map(|v| !v.is_zero()).collect();
        let mut keep = recorded.iter().copied();
        frame.points.retain(|_| keep.next().unwrap_or(false));
        s.values.retain(|v| !v.is_zero());
    }
    let Some(avg) = mean(&s.values) else {
        return empty(ctx, common.title.as_deref(), "Average", "No data");
    };
    let mut sorted = s.values.clone();
    sorted.sort();
    let (lo, hi, range_word) = match o.range {
        AverageRange::MinMax => (sorted[0], sorted[sorted.len() - 1], ("lowest", "highest")),
        AverageRange::P10P90 => (
            percentile(&sorted, 1).unwrap_or(sorted[0]),
            percentile(&sorted, 9).unwrap_or(sorted[sorted.len() - 1]),
            ("10th percentile", "90th percentile"),
        ),
    };
    let unit = frame.grain.unit().0;
    let label_text = common
        .title
        .clone()
        .unwrap_or_else(|| format!("{} · average per {unit}", s.label));
    let formatted = frame.fmt.exact(avg);
    let (lo_text, hi_text) = (frame.fmt.exact(lo), frame.fmt.exact(hi));
    let aria = format!(
        "{label_text}: {formatted} over {} {}; {} {lo_text}, {} {hi_text}",
        frame.points.len(),
        frame.grain.unit().1,
        range_word.0,
        range_word.1
    );
    let w = tile_width(ctx);
    let mut c = Canvas::new(w, 0.0);
    let avg_plain = Fmt::plain(avg);
    let y = figure(
        &mut c,
        PAD,
        &Figure {
            label: &label_text,
            value: formatted.clone(),
            mark: Mark {
                series: &s.name,
                x: "average",
                value: &avg_plain,
                label: &formatted,
                aria: &aria,
            },
        },
        0.0,
    );
    let (x0, x1) = (PAD, w - PAD);
    let scale = Linear::new((px(lo), px(hi)), (x0, x1));
    let bar_y = y + 10.0;
    c.open_hidden();
    c.rect(x0, bar_y, x1 - x0, 8.0, 4.0, "tr");
    let mean_x = scale.at(px(avg)).clamp(x0, x1);
    if mean_x > x0 {
        c.rect(x0, bar_y, (mean_x - x0).max(8.0), 8.0, 4.0, "c1");
    }
    // The mean marker: an ink bar ringed in the surface colour.
    c.rect(mean_x - 1.5, bar_y - 4.0, 3.0, 16.0, 1.5, "tx l-sf");
    c.close();
    // One dot per period on a strip under the bar.
    let dot_y = bar_y + 22.0;
    for (i, v) in s.values.iter().enumerate() {
        let dx = scale.at(px(*v));
        if !(x0 - 0.5..=x1 + 0.5).contains(&dx) {
            continue;
        }
        let text = frame.fmt.exact(*v);
        let plain = Fmt::plain(*v);
        let point = &frame.points[i];
        let aria = format!("{}: {text}", point.label);
        c.open_mark(&Mark {
            series: &s.name,
            x: &point.key,
            value: &plain,
            label: &text,
            aria: &aria,
        });
        c.hit_circle(dx, dot_y, 8.0);
        c.circle(dx, dot_y, 3.0, "ot", false);
        c.close_mark();
    }
    let label_y = dot_y + 20.0;
    c.text(x0, label_y, &lo_text, Anchor::Start, Font::num(SMALL), "tm");
    c.text(x1, label_y, &hi_text, Anchor::End, Font::num(SMALL), "tm");
    if metrics::width(&lo_text, SMALL) + metrics::width(&hi_text, SMALL) + 120.0 < x1 - x0 {
        let words = format!("{} – {}", range_word.0, range_word.1);
        c.text(
            f64::midpoint(x0, x1),
            label_y,
            &words,
            Anchor::Middle,
            Font::plain(SMALL),
            "tm",
        );
    }
    c.height = label_y + PAD;
    let position = |v: Dec| data::place((scale.at(px(v)).clamp(x0, x1) - x0) / (x1 - x0));
    let end = |v: Dec, text: String, words| data::RangeEnd {
        text,
        words,
        position: position(v),
    };
    let shown = data::Average {
        label: label_text,
        value: formatted,
        period,
        low: end(lo, lo_text, range_word.0),
        high: end(hi, hi_text, range_word.1),
        position: position(avg),
        latest: frame.fmt.exact(s.last()),
        spark: data::spark(&s.values),
        color: data::color("c1"),
    };
    Drawn {
        canvas: Some(c),
        figure: Ok(data::Shape::Average(shown)),
        html: None,
        title: chart_title(common.title.as_deref(), || format!("{} average", s.label)),
        alt: format!("{aria}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_interpolate_exactly() {
        let v: Vec<Dec> = (1..=11).map(|i| Dec::new(i, 0)).collect();
        assert_eq!(percentile(&v, 1), Some(Dec::new(2, 0)));
        assert_eq!(percentile(&v, 9), Some(Dec::new(10, 0)));
        let v = [Dec::new(0, 0), Dec::new(10, 0)];
        assert_eq!(Fmt::plain(percentile(&v, 1).unwrap()), "1");
        assert_eq!(percentile(&[], 1), None);
    }

    #[test]
    fn meter_states_follow_direction() {
        let d = |v| Dec::new(v, 0);
        assert_eq!(meter_state(d(50), d(40), Better::Up).0, "good");
        assert_eq!(meter_state(d(20), d(40), Better::Up).0, "c1");
        assert_eq!(meter_state(d(50), d(40), Better::Down).0, "bad");
        assert_eq!(meter_state(d(35), d(40), Better::Down).0, "warn");
        assert_eq!(meter_state(d(10), d(40), Better::Down).0, "c1");
    }
}
