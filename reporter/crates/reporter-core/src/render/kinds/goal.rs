//! `ActualVsGoal`: one Ledgeline budget bar per account with a goal in the
//! current period (the one holding today, else the last; `span=all`: every
//! period summed, paced over the whole range): a track to
//! `max(actual, 1.25 × goal)`, the fill, an ink goal marker ringed in the
//! surface colour, and a quieter pace tick where the account should be by
//! today. The words carry the verdict (`$51.90 over`, `12 mi to go`), so the
//! colour never stands alone.

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::Dec;
use ledgeline_core::reports::{AccountType, resolve_account_type};

use super::super::data::{Fmt, Frame, add, px, short_labels, sub, toward};
use super::super::dates::Day;
use super::super::metrics;
use super::super::options::{Better, Common, GoalOptions};
use super::super::svg::{Anchor, Canvas, Font, Mark};
use super::super::{Drawn, RenderContext, figure};
use super::{BODY, PAD, SMALL, chart_title, empty, heading};
use crate::Warning;
use crate::table::{Cell, DataTable, Mixed, Row, TableKind};

const ROW: f64 = 58.0;

/// One account's bar, in its goal's commodity.
struct Bar {
    name: String,
    label: String,
    actual: Dec,
    goal: Dec,
    /// `(actual, goal)` as written on the bar: the amounts, or, when they
    /// are on opposite sides of zero, with the journal's own signs.
    written: (Dec, Dec),
    fmt: Fmt,
}
const TRACK: f64 = 8.0;

/// Where an account stands against its goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Exactly at the goal.
    OnPlan,
    /// Spending: under the goal and at or under pace.
    Left,
    /// Spending: under the goal but ahead of pace.
    AheadOfPace,
    /// Spending: past the goal.
    Over,
    /// Earning: short of the goal, at or ahead of pace.
    ToGo,
    /// Earning: short of the goal and behind pace.
    BehindPace,
    /// Earning: past the goal.
    AboveTarget,
}

impl Verdict {
    /// The fill's class.
    fn class(self) -> &'static str {
        match self {
            Self::OnPlan | Self::Left | Self::ToGo | Self::AboveTarget => "good",
            Self::AheadOfPace => "warn",
            Self::Over => "bad",
            Self::BehindPace => "info",
        }
    }
}

/// How far through its period today is: `(elapsed, length)` in days, today
/// counted. `None` when today is outside the period (no pace to show).
pub(super) fn elapsed(start: Day, end: Day, today: Day) -> Option<(i64, i64)> {
    (today >= start && today < end).then(|| (today.0 - start.0 + 1, end.0 - start.0))
}

/// The verdict, exactly: `actual` and `goal` are the way up the goal is
/// ([`toward`]); `pace` is `(elapsed, length)` days.
pub(super) fn verdict(
    actual: Dec,
    goal: Dec,
    better: Better,
    pace: Option<(i64, i64)>,
) -> (Verdict, Dec) {
    let expected = |(e, len): (i64, i64)| -> Option<Dec> {
        goal.mul(Dec::new(i128::from(e), 0))
            .ok()?
            .div(Dec::new(i128::from(len), 0), goal.places + 4)
            .ok()
            .map(|(q, _)| q)
    };
    let pace_goal = pace.and_then(expected);
    if actual == goal {
        return (Verdict::OnPlan, Dec::zero());
    }
    match better {
        Better::Down if actual > goal => (Verdict::Over, sub(actual, goal)),
        Better::Down => match pace_goal {
            Some(p) if actual > p => (Verdict::AheadOfPace, sub(actual, p)),
            _ => (Verdict::Left, sub(goal, actual)),
        },
        Better::Up if actual > goal => (Verdict::AboveTarget, sub(actual, goal)),
        Better::Up => match pace_goal {
            Some(p) if actual < p => (Verdict::BehindPace, sub(p, actual)),
            _ => (Verdict::ToGo, sub(goal, actual)),
        },
    }
}

/// The direction for an account with no `better=` and no tag: spending
/// accounts (expenses, liabilities) want less; anything else more. By its
/// declared type (`kind`), else by the names hledger knows.
fn inferred(name: &str, kind: Option<AccountType>) -> Better {
    match kind.or_else(|| resolve_account_type(name, &BTreeMap::new())) {
        Some(AccountType::Expense | AccountType::Liability) => Better::Down,
        _ => Better::Up,
    }
}

fn words(v: Verdict, amount: &str) -> String {
    match v {
        Verdict::OnPlan => "on plan".to_string(),
        Verdict::Left => format!("{amount} left"),
        Verdict::AheadOfPace => format!("{amount} ahead of pace"),
        Verdict::Over => format!("{amount} over"),
        Verdict::ToGo => format!("{amount} to go"),
        Verdict::BehindPace => format!("{amount} behind pace"),
        Verdict::AboveTarget => format!("{amount} above target"),
    }
}

/// One account's bar over `cells` (one column, or every one summed): actual
/// and goal in the goal's commodity (in a report at cost or market value,
/// one amounts were converted to, when a goal has it). `None` when no cell
/// has a goal, or the goals are all in other commodities than `commodity=`.
/// Both read the way up the row's goals are ([`toward`]), in every column, so
/// income in a period with no goal of its own still reads as an amount.
fn bar(
    row: &Row,
    label: String,
    cells: &[Cell],
    table: &DataTable,
    common: &Common,
    warnings: &mut Vec<Warning>,
) -> Option<Bar> {
    let name = row.name.as_str();
    let goals: Vec<&Mixed> = cells.iter().filter_map(|c| c.goal.as_ref()).collect();
    if goals.is_empty() {
        return None;
    }
    let goal_commodities: Vec<&str> = goals.iter().flat_map(|g| g.commodities()).collect();
    let converted: BTreeSet<&str> = goal_commodities
        .iter()
        .copied()
        .filter(|c| table.is_shown_commodity(c))
        .collect();
    let commodity = match &common.commodity {
        Some(wanted) => wanted.clone(),
        None => goal_commodities
            .iter()
            .find(|c| converted.contains(*c))
            .or(goal_commodities.first())
            .copied()
            .or_else(|| cells.iter().find_map(|c| c.value.commodities().next()))
            .unwrap_or("")
            .to_string(),
    };
    if converted.len() > 1 {
        warnings.push(Warning::new(
            None,
            format!("{name}: the goal has several commodities; showing {commodity}"),
        ));
    }
    if !goal_commodities.is_empty() && !goal_commodities.contains(&commodity.as_str()) {
        return None;
    }
    // Summed from the first cell, not from zero, so one column reads exactly
    // as it is written.
    let way_up = row
        .cells
        .iter()
        .filter_map(|c| c.goal.as_ref())
        .map(|g| g.get(&commodity))
        .find(|g| !g.is_zero())
        .unwrap_or_else(Dec::zero);
    let total = |values: Vec<Dec>| values.into_iter().reduce(add).unwrap_or_else(Dec::zero);
    let signed = (
        total(cells.iter().map(|c| c.value.get(&commodity)).collect()),
        total(goals.iter().map(|g| g.get(&commodity)).collect()),
    );
    let (actual, goal) = (toward(signed.0, way_up), toward(signed.1, way_up));
    Some(Bar {
        name: name.to_string(),
        label,
        actual,
        goal,
        written: if actual < Dec::zero() {
            signed
        } else {
            (actual, goal)
        },
        fmt: Fmt::new(table, &commodity, common),
    })
}

pub(super) fn draw(
    table: &DataTable,
    o: GoalOptions,
    common: &Common,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    // Each bar is read in its own goal's commodity (rows don't share an
    // axis), so the frame is only for the periods and the short labels, and
    // its "other commodities" warning doesn't apply.
    let frame = Frame::build(table, common, &mut Vec::new());
    let has_goals = table
        .rows
        .iter()
        .any(|r| r.cells.iter().any(|c| c.goal.is_some()));
    if table.kind != TableKind::Budget || !has_goals || frame.points.is_empty() {
        warnings.push(Warning::new(
            None,
            "ActualVsGoal needs goals: add --budget to the source (and a `~` budget to the journal)",
        ));
        return empty(ctx, common.title.as_deref(), "ActualVsGoal", "No goals");
    }
    let today = ctx.today();
    let last = frame.points.len() - 1;
    // The columns read: the period holding today (else the last), or with
    // `span=all` every one, summed (Ledgeline's Budget "whole range").
    let (from, to) = if o.span_all {
        (0, last)
    } else {
        let column = today
            .and_then(|t| {
                frame.points.iter().position(|p| match (p.start, p.end) {
                    (Some(s), Some(e)) => t >= s && t < e,
                    _ => false,
                })
            })
            .unwrap_or(last);
        (column, column)
    };
    let (first, final_point) = (&frame.points[from], &frame.points[to]);
    let pace = match (o.pace, first.start, final_point.end, today) {
        (true, Some(s), Some(e), Some(t)) => elapsed(s, e, t),
        _ => None,
    };
    let (span_label, span_key) = if from == to {
        (first.label.clone(), first.key.clone())
    } else {
        (
            format!("{} – {}", first.label, final_point.label),
            "total".to_string(),
        )
    };
    let names: Vec<&str> = table.rows.iter().map(|r| r.name.as_str()).collect();
    let mut rows: Vec<Bar> = table
        .rows
        .iter()
        .zip(short_labels(&names))
        .filter_map(|(row, label)| {
            let cells = row.cells.get(from..(to + 1).min(row.cells.len()))?;
            bar(row, label, cells, table, common, warnings)
        })
        .collect();
    if let Some(limit) = common.limit {
        rows.truncate(limit);
    }
    if rows.is_empty() {
        return empty(
            ctx,
            common.title.as_deref(),
            "ActualVsGoal",
            if o.span_all {
                "No goals in this range"
            } else {
                "No goals this period"
            },
        );
    }

    let w = ctx.width_px();
    let mut c = Canvas::new(w, 0.0);
    let mut y = heading(&mut c, common.title.as_deref());
    let period_note = match pace {
        Some((e, len)) => format!("{span_label} · day {e} of {len}"),
        None => span_label.clone(),
    };
    c.text(
        PAD,
        y + 10.0,
        &period_note,
        Anchor::Start,
        Font::num(SMALL),
        "tm",
    );
    y += 20.0;
    let track_w = w - 2.0 * PAD;
    let mut alt_rows = Vec::new();
    let mut shown = Vec::new();
    for s in &rows {
        let (actual, goal) = (s.actual, s.goal);
        let hint = ctx.hint(&s.name);
        let better = o
            .better
            .or_else(|| hint.and_then(|h| h.better))
            .unwrap_or_else(|| inferred(&s.name, hint.and_then(|h| h.kind)));
        let (v, amount) = verdict(actual, goal, better, pace);
        let remainder = words(v, &s.fmt.exact(amount));
        let written = (s.fmt.exact(s.written.0), s.fmt.exact(s.written.1));
        let figures = format!("{} of {}", written.0, written.1);
        let pct = if goal.is_zero() {
            None
        } else {
            actual
                .div(goal, 8)
                .ok()
                .and_then(|(r, _)| r.mul(Dec::new(100, 0)).ok())
                .map(|p| format!("{}%", Fmt::plain(p.rounded(0).unwrap_or(p))))
        };
        let aria = format!(
            "{}: {figures}{}, {remainder}",
            s.label,
            pct.as_ref().map(|p| format!(" ({p})")).unwrap_or_default()
        );
        alt_rows.push(format!("{} {figures}, {remainder}", s.label));
        let plain = Fmt::plain(s.written.0);
        c.open_mark(&Mark {
            series: &s.name,
            x: &span_key,
            value: &plain,
            label: &figures,
            aria: &aria,
        });
        c.hit_rect(PAD / 2.0, y, w - PAD, ROW - 4.0);
        let figures_w = metrics::width(&figures, BODY);
        let label = metrics::truncate(&s.label, BODY, track_w - figures_w - 16.0);
        c.text(
            PAD,
            y + 14.0,
            &label,
            Anchor::Start,
            Font::plain(BODY),
            "tx",
        );
        c.text(
            w - PAD,
            y + 14.0,
            &figures,
            Anchor::End,
            Font::num(BODY),
            "tx",
        );
        // The bar.
        let ty = y + 24.0;
        let max = px(actual).max(px(goal) * 1.25).max(f64::EPSILON);
        let at = |v: f64| PAD + track_w * (v / max).clamp(0.0, 1.0);
        c.rect(PAD, ty, track_w, TRACK, TRACK / 2.0, "tr");
        let fill = at(px(actual)) - PAD;
        if fill > 0.0 {
            c.rect(PAD, ty, fill.max(TRACK), TRACK, TRACK / 2.0, v.class());
        }
        // Left out where it would sit on the goal marker.
        let pace_value = pace
            .map(|(e, len)| px(goal) * e as f64 / len as f64)
            .filter(|p| (at(*p) - at(px(goal))).abs() >= 2.0);
        if let Some(p) = pace_value {
            // Ink at half strength, so it reads over the track and the
            // fill alike, quieter than the goal marker.
            let tick = at(p);
            c.rect_faded((tick - 1.0, ty + 1.0, 2.0, TRACK - 2.0), 0.0, "tx", 0.55);
        }
        // The goal marker: taller than the track, ringed in the surface.
        let gx = at(px(goal));
        c.rect(gx - 1.5, ty - 4.0, 3.0, TRACK + 8.0, 1.5, "tx l-sf");
        c.text(
            PAD,
            ty + TRACK + 16.0,
            &remainder,
            Anchor::Start,
            Font::num(SMALL),
            "tm",
        );
        if let Some(p) = &pct {
            c.text(
                w - PAD,
                ty + TRACK + 16.0,
                p,
                Anchor::End,
                Font::num(SMALL),
                "tm",
            );
        }
        c.close_mark();
        y += ROW;
        let position = |v: f64| figure::share(v, max).unwrap_or(0.0);
        shown.push(figure::GoalRow {
            label: s.label.clone(),
            actual: written.0,
            goal: written.1,
            words: remainder,
            share: position(px(actual)),
            marker: position(px(goal)),
            pace: pace_value.map(position),
            tone: figure::Tone::of(v.class()),
        });
    }
    c.height = y + PAD - 10.0;
    Drawn {
        canvas: Some(c),
        figure: Ok(figure::Shape::Goal {
            period: period_note.clone(),
            rows: shown,
        }),
        html: None,
        title: chart_title(common.title.as_deref(), || format!("Goals, {span_label}")),
        alt: format!(
            "Actual against goal, {period_note}: {}.",
            alt_rows.join("; ")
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
    fn spending_verdicts() {
        assert_eq!(verdict(d(450), d(400), Better::Down, None).0, Verdict::Over);
        assert_eq!(verdict(d(450), d(400), Better::Down, None).1, d(50));
        assert_eq!(verdict(d(100), d(400), Better::Down, None).0, Verdict::Left);
        // Day 10 of 30: pace is 133.33; 200 spent is ahead of pace.
        assert_eq!(
            verdict(d(200), d(400), Better::Down, Some((10, 30))).0,
            Verdict::AheadOfPace
        );
        assert_eq!(
            verdict(d(100), d(400), Better::Down, Some((10, 30))).0,
            Verdict::Left
        );
        assert_eq!(
            verdict(d(400), d(400), Better::Down, None).0,
            Verdict::OnPlan
        );
    }

    #[test]
    fn earning_verdicts_never_go_red() {
        assert_eq!(
            verdict(d(10), d(40), Better::Up, Some((20, 30))).0,
            Verdict::BehindPace
        );
        assert_eq!(
            verdict(d(30), d(40), Better::Up, Some((20, 30))).0,
            Verdict::ToGo
        );
        assert_eq!(
            verdict(d(50), d(40), Better::Up, None).0,
            Verdict::AboveTarget
        );
        for v in [Verdict::BehindPace, Verdict::ToGo, Verdict::AboveTarget] {
            assert_ne!(v.class(), "bad");
        }
    }

    #[test]
    fn pace_counts_today() {
        let s = Day::parse("2026-11-01").unwrap();
        let e = Day::parse("2026-12-01").unwrap();
        assert_eq!(
            elapsed(s, e, Day::parse("2026-11-01").unwrap()),
            Some((1, 30))
        );
        assert_eq!(
            elapsed(s, e, Day::parse("2026-11-30").unwrap()),
            Some((30, 30))
        );
        assert_eq!(elapsed(s, e, Day::parse("2026-12-01").unwrap()), None);
    }

    #[test]
    fn direction_is_the_types_and_falls_back_to_the_name() {
        assert_eq!(inferred("expenses:food", None), Better::Down);
        assert_eq!(inferred("fitness:run", None), Better::Up);
        let (spending, earning) = (Some(AccountType::Expense), Some(AccountType::Revenue));
        assert_eq!(inferred("ausgaben", spending), Better::Down);
        assert_eq!(inferred("expenses:refunds", earning), Better::Up);
    }
}
