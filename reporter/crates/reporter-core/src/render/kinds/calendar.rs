//! `Calendar`: a GitHub / Loop style day heatmap. One column per week,
//! weekdays down (Monday first unless `week-start=sunday`), `weeks=`
//! columns ending with the week holding today (or a later day with
//! something on it). One hue, lighter to darker
//! (dataviz: sequential), the empty track for a day with nothing; a legend
//! from "Less" to "More" (or to the goal).

use std::collections::BTreeMap;

use ledgeline_core::Dec;

use super::super::data::{Fmt, Frame, Grain, abs, meets, toward};
use super::super::dates::{Day, WEEKDAYS, month_name};
use super::super::metrics;
use super::super::options::{Better, CalendarOptions, Common};
use super::super::svg::{Anchor, Canvas, Font, Mark};
use super::super::{Drawn, RenderContext, figure};
use super::tiles::direction;
use super::{PAD, SMALL, chart_title, empty, heading};
use crate::Warning;
use crate::table::DataTable;

/// The fill opacity of each level (0 is the empty track).
const LEVELS: [f64; 5] = [0.0, 0.3, 0.5, 0.75, 1.0];
const GAP: f64 = 3.0;
const MAX_CELL: f64 = 14.0;
const DAY_LABELS: f64 = 30.0;

/// The first day of the week holding `day` (`sunday_first`: weeks start on
/// Sunday).
#[must_use]
pub(super) fn week_start(day: Day, sunday_first: bool) -> Day {
    let offset = if sunday_first {
        (day.weekday() + 1) % 7
    } else {
        day.weekday()
    };
    day.plus(-i64::from(offset))
}

/// A day's level, 0–4. With a goal: 4 when met, else thirds of the way
/// there, or, for a limit (less is better), of the way back to it.
/// Without: the quartile among the window's non-zero days (`cuts` are the
/// 25th, 50th and 75th percentile values); a day at or past the 75th is
/// full, so a done/not-done habit shows every done day full.
pub(super) fn level(
    value: Dec,
    goal: Option<Dec>,
    better: Option<Better>,
    cuts: &[Dec; 3],
) -> usize {
    if value.is_zero() {
        return 0;
    }
    match goal.filter(|g| !g.is_zero()) {
        Some(g) => {
            let met = meets(value, g, better);
            let (value, g) = (toward(value, g), toward(g, g));
            let (v, g) = match better {
                Some(Better::Down) => (g, value),
                _ => (value, g),
            };
            let times = |x: Dec, k: i128| x.mul(Dec::new(k, 0)).unwrap_or(x);
            if met {
                4
            } else if times(v, 3) >= times(g, 2) {
                3
            } else if times(v, 3) >= g {
                2
            } else {
                1
            }
        }
        None if abs(value) >= cuts[2] => 4,
        None => 1 + cuts.iter().filter(|c| abs(value) > **c).count(),
    }
}

/// The 25th, 50th and 75th percentile (nearest rank) of the non-zero
/// magnitudes.
fn quartiles(values: impl Iterator<Item = Dec>) -> [Dec; 3] {
    let mut v: Vec<Dec> = values.map(abs).filter(|v| !v.is_zero()).collect();
    v.sort();
    if v.is_empty() {
        return [Dec::zero(); 3];
    }
    let at = |q: usize| {
        v[((v.len() * q).div_ceil(4))
            .saturating_sub(1)
            .min(v.len() - 1)]
    };
    [at(1), at(2), at(3)]
}

pub(super) fn draw(
    table: &DataTable,
    o: &CalendarOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let mut frame = Frame::build(table, common, warnings);
    if frame.is_empty() {
        return empty(ctx, common.title.as_deref(), "Calendar", "No data");
    }
    if frame.grain != Grain::Day {
        warnings.push(Warning::new(
            None,
            "Calendar shows days: add -D to the source",
        ));
        return Drawn {
            chart: None,
            figure: Err("A calendar needs one number a day.".to_string()),
            ..empty(
                ctx,
                common.title.as_deref(),
                "Calendar",
                "Needs daily data (-D)",
            )
        };
    }
    frame.drop_empty_ahead(ctx.today());
    let days: BTreeMap<Day, (Dec, Option<Dec>)> = frame
        .points
        .iter()
        .zip(frame.totals.iter().zip(&frame.total_goals))
        .filter_map(|(p, (v, g))| Some((p.start?, (*v, *g))))
        .collect();
    let Some((&last_day, _)) = days.iter().next_back() else {
        return empty(ctx, common.title.as_deref(), "Calendar", "No data");
    };
    let better = direction(None, &frame.total_series(), ctx);
    let today = ctx.today();
    let end = today.map_or(last_day, |t| t.max(last_day));
    let weeks = o.weeks;
    let first = week_start(end, o.sunday_first).plus(-7 * (i64::try_from(weeks).unwrap_or(1) - 1));
    let window = days.range(first..=end);
    let cuts = quartiles(window.clone().map(|(_, (v, _))| *v));

    let avail = ctx.width_px() - 2.0 * PAD - DAY_LABELS;
    let cell = (avail / weeks as f64 - GAP).clamp(4.0, MAX_CELL).floor();
    let pitch = cell + GAP;
    let grid_w = pitch * weeks as f64 - GAP;
    let w = (2.0 * PAD + DAY_LABELS + grid_w).max(220.0);
    let mut c = Canvas::new(w, 0.0);
    let top = heading(&mut c, common.title.as_deref());
    let x0 = PAD + DAY_LABELS;
    let y0 = top + 16.0;

    // Month labels over the first column holding a month's first day.
    c.open_hidden();
    let mut last_label_end = f64::NEG_INFINITY;
    for col in 0..weeks {
        let col_start = first.plus(7 * col as i64);
        let has_first = (0..7).map(|d| col_start.plus(d)).find(|d| d.ymd().2 == 1);
        let label_day = match (col, has_first) {
            (_, Some(d)) => Some(d),
            (0, None) => Some(col_start),
            _ => None,
        };
        if let Some(d) = label_day {
            let (_, m, _) = d.ymd();
            let x = x0 + col as f64 * pitch;
            let text = month_name(m);
            if x > last_label_end + 4.0 && x + metrics::width(text, SMALL) <= w - PAD + 1.0 {
                c.text(x, y0 - 5.0, text, Anchor::Start, Font::plain(SMALL), "tm");
                last_label_end = x + metrics::width(text, SMALL);
            }
        }
    }
    // Weekday labels on alternate rows.
    for row in [0_usize, 2, 4] {
        let name = if o.sunday_first {
            WEEKDAYS[(row + 6) % 7]
        } else {
            WEEKDAYS[row]
        };
        let y = y0 + row as f64 * pitch + cell / 2.0 + 4.0;
        c.text(PAD, y, name, Anchor::Start, Font::plain(SMALL - 1.0), "tm");
    }
    c.close();

    let mut shown = Vec::new();
    let mut met = 0;
    let mut active = 0;
    let mut counted = 0;
    for col in 0..weeks {
        for row in 0..7 {
            let day = first.plus(7 * col as i64 + row);
            if day > end {
                continue;
            }
            counted += 1;
            let (value, goal) = days.get(&day).copied().unwrap_or((Dec::zero(), None));
            let goal = o.goal.or(goal);
            let lvl = level(value, goal, better, &cuts);
            if !value.is_zero() {
                active += 1;
            }
            if lvl == 4 && goal.is_some() {
                met += 1;
            }
            let x = x0 + col as f64 * pitch;
            let y = y0 + row as f64 * pitch;
            let text = frame.fmt.exact(value);
            let (yy, mm, dd) = day.ymd();
            let goal_text = goal
                .map(|g| format!(" (goal {})", frame.fmt.exact(g)))
                .unwrap_or_default();
            let aria = format!("{} {dd}, {yy}: {text}{goal_text}", month_name(mm));
            let iso = day.iso();
            let plain = Fmt::plain(value);
            c.open_mark(&Mark {
                series: "total",
                x: &iso,
                value: &plain,
                label: &text,
                aria: &aria,
            });
            c.hit_rect(x - GAP / 2.0, y - GAP / 2.0, pitch, pitch);
            if lvl == 0 {
                c.rect(x, y, cell, cell, 2.0, "tr");
            } else {
                c.rect_faded((x, y, cell, cell), 2.0, "c1", LEVELS[lvl]);
            }
            c.close_mark();
            shown.push(figure::CalendarDay {
                day: iso,
                level: lvl,
                text,
            });
        }
    }

    // The scale legend.
    let ly = y0 + 7.0 * pitch + 10.0;
    let goal_word = o
        .goal
        .map(|g| format!("goal {}", frame.fmt.exact(g)))
        .or_else(|| {
            frame
                .total_goals
                .iter()
                .any(Option::is_some)
                .then(|| "goal".to_string())
        });
    let (lo, hi) = match &goal_word {
        Some(g) if better == Some(Better::Down) => ("Over".to_string(), g.clone()),
        Some(g) => ("0".to_string(), g.clone()),
        None => ("Less".to_string(), "More".to_string()),
    };
    let sw = cell.min(11.0);
    let hi_w = metrics::width(&hi, SMALL);
    let lo_w = metrics::width(&lo, SMALL);
    // Right-aligned under the grid, but never past the left edge.
    let mut lx = (x0 + grid_w - hi_w - 6.0 - 5.0 * (sw + 3.0)).max(PAD + lo_w + 6.0);
    c.open_hidden();
    c.text(
        lx - 6.0,
        ly + sw - 1.0,
        &lo,
        Anchor::End,
        Font::plain(SMALL),
        "tm",
    );
    for (i, opacity) in LEVELS.iter().enumerate() {
        if i == 0 {
            c.rect(lx, ly, sw, sw, 2.0, "tr");
        } else {
            c.rect_faded((lx, ly, sw, sw), 2.0, "c1", *opacity);
        }
        lx += sw + 3.0;
    }
    c.text(
        lx + 3.0,
        ly + sw - 1.0,
        &hi,
        Anchor::Start,
        Font::plain(SMALL),
        "tm",
    );
    c.close();
    c.width = c.width.max(lx + 3.0 + hi_w + PAD);
    c.height = ly + sw + PAD;
    let goal_alt = if goal_word.is_some() {
        format!(", goal met on {met}")
    } else {
        String::new()
    };
    Drawn {
        canvas: Some(c),
        chart: None,
        figure: Ok(figure::Shape::Calendar(figure::Calendar {
            week_start: if o.sunday_first { "sunday" } else { "monday" },
            days: shown,
            color: figure::color("c1"),
        })),
        html: None,
        title: chart_title(common.title.as_deref(), || "Calendar".to_string()),
        alt: format!(
            "Calendar of {weeks} weeks to {}: {active} of {counted} days with entries{goal_alt}.",
            end.iso()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(v: i128) -> Dec {
        Dec::new(v, 0)
    }

    #[test]
    fn weeks_start_on_monday_or_sunday() {
        // 2026-12-02 is a Wednesday.
        let wed = Day::parse("2026-12-02").unwrap();
        assert_eq!(week_start(wed, false).iso(), "2026-11-30");
        assert_eq!(week_start(wed, true).iso(), "2026-11-29");
        let sun = Day::parse("2026-12-06").unwrap();
        assert_eq!(week_start(sun, false).iso(), "2026-11-30");
        assert_eq!(week_start(sun, true).iso(), "2026-12-06");
        let mon = Day::parse("2026-11-30").unwrap();
        assert_eq!(week_start(mon, false), mon);
    }

    #[test]
    fn levels_with_and_without_goal() {
        let none = [d(1), d(2), d(3)];
        assert_eq!(level(d(0), None, None, &none), 0);
        assert_eq!(level(d(1), None, None, &none), 1);
        assert_eq!(level(d(3), None, None, &none), 4);
        // A check habit: every done day is the same, and full.
        assert_eq!(level(d(1), None, None, &[d(1), d(1), d(1)]), 4);
        assert_eq!(level(d(4), None, None, &none), 4);
        assert_eq!(level(d(3), Some(d(3)), None, &none), 4);
        assert_eq!(level(d(2), Some(d(3)), None, &none), 3);
        assert_eq!(level(d(1), Some(d(3)), None, &none), 2);
        assert_eq!(level(Dec::new(5, 1), Some(d(3)), None, &none), 1);
        // A limit: full within it, lighter the further past it.
        let limit = |v: i128| level(d(v), Some(d(2)), Some(Better::Down), &none);
        assert_eq!([0, 1, 2, 3, 5, 9].map(limit), [0, 4, 4, 3, 2, 1]);
    }

    #[test]
    fn quartiles_skip_zero_days() {
        let q = quartiles([d(0), d(1), d(2), d(3), d(4)].into_iter());
        assert_eq!(q, [d(1), d(2), d(3)]);
        assert_eq!(quartiles(std::iter::empty()), [Dec::zero(); 3]);
    }
}
