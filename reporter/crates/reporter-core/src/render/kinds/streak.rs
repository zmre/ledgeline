//! `Streak`: consecutive done periods back from now, per row (each habit),
//! with the best run, Loop-style habit strength (`score=yes`) as a ring,
//! and the latest periods as a strip of dots (done, missed, rest, not yet).
//!
//! The rules are in the [render module docs](super::super). The logic is
//! [`states`], [`streaks`] and [`strength`], kept apart from the drawing so
//! they can be tested on their own.

use ledgeline_core::Dec;

use super::super::data::{Fmt, Frame, Grain, Point, Series, meets, px};
use super::super::dates::Day;
use super::super::metrics;
use super::super::options::{Better, Common, StreakOf, StreakOptions, StreakShow};
use super::super::svg::{Anchor, Canvas, Font, Mark, n};
use super::super::{Drawn, RenderContext, figure, theme};
use super::tiles::direction;
use super::{BODY, PAD, SMALL, chart_title, empty, heading};
use crate::Warning;
use crate::table::{DataTable, TableKind};

/// One period's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    /// Counted and done.
    Done,
    /// Counted and not done: breaks a streak.
    Missed,
    /// No goal this period (`of=goal`): skipped.
    Rest,
    /// Today's period, not done yet: skipped.
    NotYet,
}

impl State {
    fn dot(self) -> figure::Dot {
        match self {
            Self::Done => figure::Dot::Done,
            Self::Missed => figure::Dot::Missed,
            Self::Rest => figure::Dot::Rest,
            Self::NotYet => figure::Dot::NotYet,
        }
    }
}

/// Loop Habit Tracker's per-period multiplier for a once-per-period habit:
/// `0.5^(1/13)`, a 13-period half-life.
pub(super) fn multiplier() -> f64 {
    0.5_f64.powf(1.0 / 13.0)
}

/// Each period's state and its credit toward the score (1 when done;
/// `min(actual ÷ goal, 1)` for `of=goal`, the other way up for a limit).
/// `now` is the index of the period holding today, if any.
///
/// `better` says whether a goal is one to reach or, when less is better, a
/// limit to stay within. A period with nothing in it is a rest for a limit:
/// a table can't tell a day within it from a day nobody logged.
pub(super) fn states(
    values: &[Dec],
    goals: &[Option<Dec>],
    of: StreakOf,
    better: Option<Better>,
    now: Option<usize>,
) -> Vec<(State, f64)> {
    let limit = better == Some(Better::Down);
    values
        .iter()
        .zip(goals)
        .enumerate()
        .map(|(i, (value, goal))| {
            let (state, credit) = match of {
                StreakOf::Nonzero => {
                    if value.is_zero() {
                        (State::Missed, 0.0)
                    } else {
                        (State::Done, 1.0)
                    }
                }
                StreakOf::Goal => match goal {
                    Some(_) if limit && value.is_zero() => (State::Rest, 0.0),
                    Some(g) if !g.is_zero() => {
                        if meets(*value, *g, better) {
                            (State::Done, 1.0)
                        } else {
                            let share = px(*value) / px(*g);
                            let share = if limit { share.recip() } else { share };
                            (State::Missed, share.clamp(0.0, 1.0))
                        }
                    }
                    _ => (State::Rest, 0.0),
                },
            };
            if Some(i) == now && state != State::Done && state != State::Rest {
                (State::NotYet, 0.0)
            } else {
                (state, credit)
            }
        })
        .collect()
}

/// `(current, best)`: runs of done periods, rest and not-yet periods
/// passed over.
pub(super) fn streaks(states: &[(State, f64)]) -> (usize, usize) {
    let current = states
        .iter()
        .rev()
        .filter(|(s, _)| !matches!(s, State::Rest | State::NotYet))
        .take_while(|(s, _)| *s == State::Done)
        .count();
    let (best, _) = states.iter().fold((0, 0), |(best, run), (s, _)| match s {
        State::Done => (best.max(run + 1), run + 1),
        State::Missed => (best, 0),
        State::Rest | State::NotYet => (best, run),
    });
    (current, best)
}

/// Habit strength in `[0, 1]`: `s ← s·m + credit·(1−m)` over the counted
/// periods, from 0.
pub(super) fn strength(states: &[(State, f64)]) -> f64 {
    let m = multiplier();
    states
        .iter()
        .filter(|(s, _)| matches!(s, State::Done | State::Missed))
        .fold(0.0, |score, (_, credit)| score * m + credit * (1.0 - m))
}

/// The periods between the table's last and the one holding today, which
/// the table doesn't have (hledger ends a report at the last posting):
/// zero-valued, with no goal known.
fn extend_to_today(points: &mut Vec<Point>, grain: Grain, today: Day) -> usize {
    let mut added = 0;
    while added < 400 {
        let Some(last) = points.last() else { break };
        let (Some(start), Some(end)) = (last.start, last.end) else {
            break;
        };
        if today < end {
            break;
        }
        let Some(next) = grain.next(start).filter(|n| *n == end) else {
            break;
        };
        let Some(after) = grain.next(next) else { break };
        points.push(Point {
            key: next.iso(),
            tick: next.iso(),
            label: next.iso(),
            start: Some(next),
            end: Some(after),
        });
        added += 1;
    }
    added
}

/// The rows shown without a `limit=`.
const ROWS: usize = 6;
const ROW: f64 = 84.0;
const DOT: f64 = 5.0;
const DOT_STEP: f64 = 15.0;

pub(super) fn draw(
    table: &DataTable,
    o: StreakOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let frame = Frame::build(table, common, warnings);
    if frame.is_empty() || frame.series.is_empty() {
        return empty(ctx, common.title.as_deref(), "Streak", "No data");
    }
    let of = if o.of == StreakOf::Goal && table.kind != TableKind::Budget {
        warnings.push(Warning::new(
            None,
            "`of=goal` needs --budget in the source; counting non-zero periods",
        ));
        StreakOf::Nonzero
    } else {
        o.of
    };
    if !matches!(
        frame.grain,
        Grain::Day | Grain::Week | Grain::Month | Grain::Quarter | Grain::Year
    ) {
        warnings.push(Warning::new(
            None,
            "Streak reads periods: add -D, -W or -M to the source",
        ));
    }
    let mut points = frame.points.clone();
    let today = ctx.today();
    // Periods still to come (`-p "this month"` has a column for each) are
    // neither done nor missed.
    if let Some(t) = today
        && let Some(ahead) = points.iter().position(|p| p.start.is_some_and(|s| s > t))
    {
        points.truncate(ahead);
    }
    let virtual_from = points.len();
    if let Some(t) = today {
        extend_to_today(&mut points, frame.grain, t);
    }
    let now = today.and_then(|t| {
        points.iter().position(|p| match (p.start, p.end) {
            (Some(s), Some(e)) => t >= s && t < e,
            _ => false,
        })
    });
    let mut rows: Vec<&Series> = frame.series.iter().collect();
    if common.limit.is_none() && rows.len() > ROWS {
        warnings.push(Warning::new(
            None,
            format!(
                "showing the first {ROWS} of {count} rows; `limit={count}` shows them all",
                count = rows.len()
            ),
        ));
    }
    rows.truncate(common.limit.unwrap_or(ROWS));
    let (one, many) = frame.grain.unit();
    let unit = |count: usize| if count == 1 { one } else { many };

    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let mut y = heading(&mut c, common.title.as_deref());
    let mut alt_rows = Vec::new();
    let mut shown_rows = Vec::new();
    for (slot, s) in rows.iter().enumerate() {
        let mut values = s.values.clone();
        let mut goals = s.goals.clone();
        values.resize(points.len(), Dec::zero());
        goals.resize(points.len(), None);
        let better = direction(None, s, ctx);
        let limit = of == StreakOf::Goal && better == Some(Better::Down);
        let mut st = states(&values, &goals, of, better, now);
        // Periods past the table's end: missed (the schedule isn't known
        // there), except today's, which is not yet, and a limit's, where
        // nothing logged is a rest.
        for (i, entry) in st.iter_mut().enumerate().skip(virtual_from) {
            *entry = if Some(i) == now {
                (State::NotYet, 0.0)
            } else if limit {
                (State::Rest, 0.0)
            } else {
                (State::Missed, 0.0)
            };
        }
        let (current, best) = streaks(&st);
        let score = o.score.then(|| strength(&st));
        let color = if s.color.is_empty() {
            theme::slot_fill(slot)
        } else {
            s.color.clone()
        };

        let (big, big_unit, side) = match o.show {
            StreakShow::Current => (current, unit(current), None),
            StreakShow::Best => (best, unit(best), None),
            StreakShow::Both => (
                current,
                unit(current),
                Some(format!("best {best} {}", unit(best))),
            ),
        };
        let score_text = score.map(|v| format!("{}%", (v * 100.0).round()));
        let summary = format!(
            "{}: {} {} {}{}{}",
            s.label,
            match o.show {
                StreakShow::Best => "best streak",
                _ => "current streak",
            },
            big,
            big_unit,
            side.as_ref().map(|t| format!(", {t}")).unwrap_or_default(),
            score_text
                .as_ref()
                .map(|t| format!(", strength {t}"))
                .unwrap_or_default()
        );
        alt_rows.push(summary.clone());
        shown_rows.push(figure::StreakRow {
            label: s.label.clone(),
            count: big,
            unit: big_unit,
            best: side.is_some().then_some(best),
            score: score.map(figure::place),
            color: figure::color(&color),
            dots: st[st.len().saturating_sub(figure::MAX_DOTS)..]
                .iter()
                .map(|(state, _)| state.dot())
                .collect(),
        });
        let plain = big.to_string();
        let label_text = format!("{big} {big_unit}");
        let key = now
            .or(points.len().checked_sub(1))
            .map(|i| points[i].key.clone())
            .unwrap_or_default();
        c.open_mark(&Mark {
            series: &s.name,
            x: &key,
            value: &plain,
            label: &label_text,
            aria: &summary,
        });
        c.hit_rect(PAD / 2.0, y, w - PAD, 48.0);
        let ring_room = if score.is_some() { 56.0 } else { 0.0 };
        let label = metrics::truncate(&s.label, BODY, w - 2.0 * PAD - ring_room);
        c.text(
            PAD,
            y + 14.0,
            &label,
            Anchor::Start,
            Font::plain(BODY),
            "tm",
        );
        let big_text = big.to_string();
        c.text(
            PAD,
            y + 42.0,
            &big_text,
            Anchor::Start,
            Font::bold(26.0),
            "tx",
        );
        let unit_x = PAD + metrics::width_bold(&big_text, 26.0) + 6.0;
        c.text(
            unit_x,
            y + 42.0,
            big_unit,
            Anchor::Start,
            Font::plain(BODY),
            "tm",
        );
        if let Some(side) = &side {
            let x = unit_x + metrics::width(big_unit, BODY) + 16.0;
            c.text(x, y + 42.0, side, Anchor::Start, Font::num(BODY), "tm");
        }
        if let (Some(v), Some(text)) = (score, &score_text) {
            // The strength ring: a track and an arc from 12 o'clock.
            let (cx, cy, r) = (w - PAD - 22.0, y + 26.0, 18.0);
            let circumference = std::f64::consts::TAU * r;
            c.ring(cx, cy, r, "l-tr", 4.0, "");
            if v > 0.0 {
                c.ring(
                    cx,
                    cy,
                    r,
                    &theme::stroke_of(&color),
                    4.0,
                    &format!(
                        r#" stroke-linecap="round" stroke-dasharray="{} {}" transform="rotate(-90 {} {})""#,
                        n(circumference * v),
                        n(circumference),
                        n(cx),
                        n(cy)
                    ),
                );
            }
            c.text(cx, cy + 4.0, text, Anchor::Middle, Font::bold(10.0), "tx");
        }
        c.close_mark();

        // The strip: the latest periods, oldest on the left.
        let fit = ((w - 2.0 * PAD) / DOT_STEP).floor().max(1.0) as usize;
        let shown = st.len().min(fit);
        let first = st.len() - shown;
        let dy = y + 64.0;
        for (j, i) in (first..st.len()).enumerate() {
            let (state, _) = st[i];
            let p = &points[i];
            let cx = PAD + DOT + j as f64 * DOT_STEP;
            let value_text = frame.fmt.exact(values[i]);
            let word = match state {
                State::Done => "done",
                State::Missed => "missed",
                State::Rest => "rest",
                State::NotYet => "not yet",
            };
            let day_label = p.start.map_or_else(|| p.label.clone(), |d| d.iso());
            let aria = format!("{day_label}: {word} ({value_text})");
            let plain = Fmt::plain(values[i]);
            let dot_label = format!("{word}, {value_text}");
            c.open_mark(&Mark {
                series: &s.name,
                x: &p.key,
                value: &plain,
                label: &dot_label,
                aria: &aria,
            });
            c.hit_rect(cx - DOT_STEP / 2.0, dy - 10.0, DOT_STEP, 20.0);
            match state {
                State::Done => c.circle(cx, dy, DOT, &color, false),
                State::Missed => c.ring(cx, dy, DOT - 0.75, "l-ax", 1.5, ""),
                State::Rest => c.rect(cx - 3.0, dy - 1.0, 6.0, 2.0, 1.0, "ax"),
                State::NotYet => c.ring(
                    cx,
                    dy,
                    DOT - 0.75,
                    "l-ax",
                    1.5,
                    r#" stroke-dasharray="2 2""#,
                ),
            }
            c.close_mark();
        }
        y += ROW;
    }
    c.height = y;
    let legend_y = y + 2.0;
    c.open_hidden();
    let mut lx = PAD;
    for (word, draw) in [("done", 0), ("missed", 1), ("rest", 2), ("not yet", 3)] {
        if draw == 2 && of != StreakOf::Goal {
            continue;
        }
        if draw == 3 && now.is_none() {
            continue;
        }
        match draw {
            0 => c.circle(lx + 4.0, legend_y, 4.0, "ot", false),
            1 => c.ring(lx + 4.0, legend_y, 3.5, "l-ax", 1.5, ""),
            2 => c.rect(lx + 1.0, legend_y - 1.0, 6.0, 2.0, 1.0, "ax"),
            _ => c.ring(
                lx + 4.0,
                legend_y,
                3.5,
                "l-ax",
                1.5,
                r#" stroke-dasharray="2 2""#,
            ),
        }
        c.text(
            lx + 12.0,
            legend_y + 4.0,
            word,
            Anchor::Start,
            Font::plain(SMALL),
            "tm",
        );
        lx += 12.0 + metrics::width(word, SMALL) + 14.0;
    }
    c.close();
    c.height = legend_y + PAD;
    Drawn {
        canvas: Some(c),
        chart: None,
        figure: Ok(figure::Shape::Streak { rows: shown_rows }),
        html: None,
        title: chart_title(common.title.as_deref(), || "Streaks".to_string()),
        alt: format!("{}.", alt_rows.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(v: i128) -> Dec {
        Dec::new(v, 0)
    }

    #[test]
    fn today_not_logged_does_not_break_the_streak() {
        let st = states(
            &[d(1), d(1), d(1), d(0)],
            &[None; 4],
            StreakOf::Nonzero,
            None,
            Some(3),
        );
        assert_eq!(st[3].0, State::NotYet);
        assert_eq!(streaks(&st), (3, 3));
        // Logged today: it counts.
        let st = states(
            &[d(1), d(1), d(1), d(1)],
            &[None; 4],
            StreakOf::Nonzero,
            None,
            Some(3),
        );
        assert_eq!(streaks(&st), (4, 4));
        // Without a today, the last period is just missed.
        let st = states(
            &[d(1), d(1), d(1), d(0)],
            &[None; 4],
            StreakOf::Nonzero,
            None,
            None,
        );
        assert_eq!(streaks(&st), (0, 3));
    }

    #[test]
    fn rest_periods_neither_break_nor_count() {
        // Weekdays only: goal on 0-4, none on 5-6 (the weekend), done every weekday.
        let goals: Vec<Option<Dec>> = (0..14).map(|i| (i % 7 < 5).then(|| d(1))).collect();
        let values: Vec<Dec> = (0..14)
            .map(|i| if i % 7 < 5 { d(1) } else { d(0) })
            .collect();
        let st = states(&values, &goals, StreakOf::Goal, None, None);
        assert_eq!(st[5].0, State::Rest);
        assert_eq!(streaks(&st), (10, 10));
        // A miss on a scheduled day breaks it.
        let mut broken = values.clone();
        broken[8] = d(0);
        let st = states(&broken, &goals, StreakOf::Goal, None, None);
        // Mon–Mon done (rest across the weekend), Tue missed, Wed–Fri done.
        assert_eq!(streaks(&st), (3, 6));
    }

    #[test]
    fn partial_credit_and_goal_met() {
        let st = states(
            &[d(2), d(1)],
            &[Some(d(4)), Some(d(1))],
            StreakOf::Goal,
            None,
            None,
        );
        assert_eq!(st[0], (State::Missed, 0.5));
        assert_eq!(st[1], (State::Done, 1.0));
    }

    #[test]
    fn a_limit_gives_credit_for_how_near_it_was() {
        let st = states(
            &[d(2), d(8), d(0)],
            &[Some(d(4)); 3],
            StreakOf::Goal,
            Some(Better::Down),
            None,
        );
        assert_eq!(st[0], (State::Done, 1.0));
        assert_eq!(st[1], (State::Missed, 0.5));
        assert_eq!(st[2].0, State::Rest);
    }

    #[test]
    fn strength_follows_loop() {
        let m = multiplier();
        assert!((m - 0.948_08).abs() < 1e-4);
        let done = vec![(State::Done, 1.0); 13];
        // After one half-life of perfect days: 1 - 0.5.
        assert!((strength(&done) - 0.5).abs() < 1e-9);
        let rests = vec![(State::Done, 1.0), (State::Rest, 0.0), (State::NotYet, 0.0)];
        assert!((strength(&rests) - (1.0 - m)).abs() < 1e-12);
        assert_eq!(strength(&[]), 0.0);
    }

    #[test]
    fn extends_to_today_with_missed_periods() {
        let start = Day::parse("2026-11-28").unwrap();
        let mut points = vec![Point {
            key: start.iso(),
            tick: String::new(),
            label: String::new(),
            start: Some(start),
            end: Some(start.plus(1)),
        }];
        let added = extend_to_today(&mut points, Grain::Day, Day::parse("2026-12-01").unwrap());
        assert_eq!(added, 3);
        assert_eq!(points.last().unwrap().key, "2026-12-01");
    }
}
