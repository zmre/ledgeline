//! A display as data: what a native widget needs to draw what the SVG
//! shows, without an SVG.
//!
//! Each kind fills its figure from the same values it draws its canvas with
//! (the folded series, the axis, the verdict, the streak), so the two can't
//! disagree. Text comes formatted; a number is only for geometry. Colours are
//! resolved to hex for light and dark, from the snapshot palette
//! ([`theme::color`]).
//!
//! A table, a pie and a template have no figure: [`why_not`] says so in
//! words. A display with nothing to draw has none either, and says what it
//! would have written in its place ("No data").

use serde::Serialize;

use super::data::{Fmt, Frame, Series, px};
use super::kinds::compact;
use super::scale::Ticks;
use super::theme::{self, Color};
use crate::blocks::KindId;
use crate::grammar::BlockBody;
use ledgeline_core::Dec;

/// One display, drawn as data.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Figure {
    /// What kind it is, with that kind's own fields.
    #[serde(flatten)]
    pub shape: Shape,
    /// The chart's name: its `title=`, else what it shows.
    pub title: String,
    /// What it shows, in words (the SVG's `<desc>`).
    pub alt: String,
}

/// A figure's kind and fields.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Shape {
    /// `Value`.
    Value(Value),
    /// `ValueChange`.
    Change(Change),
    /// `Average`.
    Average(Average),
    /// `Top`.
    Top {
        /// Largest first, "(other)" last.
        rows: Vec<TopRow>,
    },
    /// `Bar`.
    Bar(Bar),
    /// `Line`.
    Line(Line),
    /// `ActualVsGoal`.
    Goal {
        /// The period the rows are for (`Dec 2026 · day 23 of 31`).
        period: String,
        /// One per account with a goal.
        rows: Vec<GoalRow>,
    },
    /// `Streak`.
    Streak {
        /// One per habit.
        rows: Vec<StreakRow>,
    },
    /// `Calendar`.
    Calendar(Calendar),
}

/// Whether a colour says good or bad. Always beside words that say it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    /// Met, on pace, better.
    Good,
    /// Near a limit, ahead of pace.
    Warn,
    /// Over a limit, worse.
    Bad,
    /// Behind, calmly.
    Info,
    /// No verdict.
    None,
}

impl Tone {
    /// The tone of a status colour class; none for any other class.
    pub(crate) fn of(class: &str) -> Self {
        match class {
            "good" => Self::Good,
            "warn" => Self::Warn,
            "bad" => Self::Bad,
            "info" => Self::Info,
            _ => Self::None,
        }
    }
}

/// `Value`: one number, with a meter toward its goal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Value {
    /// What the number is.
    pub label: String,
    /// The number.
    pub value: String,
    /// The time it covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
    /// Its goal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<Meter>,
    /// The latest periods, oldest first, at most twelve.
    pub spark: Vec<f64>,
    /// The accent.
    pub color: Color,
}

/// How far a value is toward its goal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Meter {
    /// `60% of 15 mi goal`.
    pub text: String,
    /// The filled part, 0–1.
    pub share: f64,
    /// The verdict (`goal met`), when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
    /// The verdict's colour.
    pub tone: Tone,
}

/// Which way a value went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// More than before.
    Up,
    /// Less than before.
    Down,
    /// The same.
    Flat,
    /// There is nothing to compare with.
    None,
}

/// `ValueChange`: the latest number against an earlier one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    /// What the number is.
    pub label: String,
    /// The number.
    pub value: String,
    /// The difference (`+3 mi (25%)`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    /// Which way it went.
    pub direction: Direction,
    /// Whether that is good.
    pub tone: Tone,
    /// `better` or `worse`, when the direction is known to be either.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<&'static str>,
    /// What it is compared with (`vs Nov 2026`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compared: Option<String>,
    /// The time the number covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
    /// The latest periods, oldest first, at most twelve.
    pub spark: Vec<f64>,
    /// The accent.
    pub color: Color,
}

/// One end of an [`Average`]'s range.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RangeEnd {
    /// The value there.
    pub text: String,
    /// What it is (`lowest`, `90th percentile`).
    pub words: &'static str,
    /// Where it is on the bar, 0–1.
    pub position: f64,
}

/// `Average`: the mean of the periods on their range.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Average {
    /// What the number is.
    pub label: String,
    /// The mean.
    pub value: String,
    /// The time it covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
    /// The range's low end.
    pub low: RangeEnd,
    /// The range's high end.
    pub high: RangeEnd,
    /// Where the mean is between them, 0–1.
    pub position: f64,
    /// The latest period's value.
    pub latest: String,
    /// The latest periods, oldest first, at most twelve.
    pub spark: Vec<f64>,
    /// The accent.
    pub color: Color,
}

/// One bar of a `Top`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopRow {
    /// The row's name.
    pub label: String,
    /// Its value (with its sign).
    pub value: String,
    /// Its size against the largest row's, 0–1.
    pub share: f64,
    /// The bar's colour.
    pub color: Color,
}

/// One place on a chart's category axis.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Point {
    /// A stable key.
    pub key: String,
    /// The short axis label (`Dec 7`).
    pub tick: String,
    /// The full label (`week of Dec 7, 2026`).
    pub label: String,
    /// Its first day, ISO, when it is dated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
}

/// One series, with a value for each of the chart's points.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Values {
    /// The full name (an account).
    pub name: String,
    /// The name shown.
    pub label: String,
    /// Its colour.
    pub color: Color,
    /// One per point.
    pub values: Vec<f64>,
    /// The same, formatted.
    pub texts: Vec<String>,
}

/// One tick of the value axis.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tick {
    /// Where it is.
    pub value: f64,
    /// What it says.
    pub text: String,
}

/// `goal-line=`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalLine {
    /// Where it is.
    pub value: f64,
    /// What it says (`goal 15 mi`).
    pub text: String,
}

/// `Bar`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bar {
    /// The category axis, in order.
    pub points: Vec<Point>,
    /// The series, in legend order ("(other)" last).
    pub series: Vec<Values>,
    /// The value axis, low to high.
    pub ticks: Vec<Tick>,
    /// Series on top of each other rather than side by side.
    pub stacked: bool,
    /// Bars across rather than columns up.
    pub horizontal: bool,
    /// The threshold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_line: Option<GoalLine>,
}

/// `Line`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// The time axis, in order. Readings are irregular: place dated points by
    /// their day.
    pub points: Vec<Point>,
    /// The series, in legend order ("(other)" last).
    pub series: Vec<Values>,
    /// The value axis, low to high.
    pub ticks: Vec<Tick>,
    /// A wash under each line.
    pub area: bool,
    /// The threshold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_line: Option<GoalLine>,
}

/// One account against its goal. Positions are on the track, 0–1.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalRow {
    /// The account.
    pub label: String,
    /// What was done or spent.
    pub actual: String,
    /// The goal.
    pub goal: String,
    /// The verdict (`$51.90 over`).
    pub words: String,
    /// How far the bar is filled.
    pub share: f64,
    /// Where the goal is.
    pub marker: f64,
    /// Where the account should be by today, when that isn't at the goal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pace: Option<f64>,
    /// The verdict's colour.
    pub tone: Tone,
}

/// One period of a streak's strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Dot {
    /// Done.
    Done,
    /// Not done.
    Missed,
    /// Nothing was due.
    Rest,
    /// The period isn't over.
    NotYet,
}

/// One habit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StreakRow {
    /// The habit.
    pub label: String,
    /// The streak shown: the current one, or with `show=best` the best.
    pub count: usize,
    /// What it counts, agreeing with [`Self::count`] (`day`, `weeks`).
    pub unit: &'static str,
    /// The best streak, with `show=both`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<usize>,
    /// Habit strength, 0–1, with `score=yes`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// The habit's colour.
    pub color: Color,
    /// The latest periods, oldest first, at most [`MAX_DOTS`].
    pub dots: Vec<Dot>,
}

/// The most dots a [`StreakRow`] has: a month of days.
pub const MAX_DOTS: usize = 31;

/// `Calendar`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    /// `monday` or `sunday`.
    pub week_start: &'static str,
    /// Every day drawn, in order; a day with nothing is level 0.
    pub days: Vec<CalendarDay>,
    /// The full level's colour.
    pub color: Color,
}

/// One day of a [`Calendar`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalendarDay {
    /// ISO date.
    pub day: String,
    /// 0 (nothing) to 4 (full).
    pub level: usize,
    /// The value.
    pub text: String,
}

/// The word for a display type in the files: a figure's `kind`, and for a
/// type without one its own name.
#[must_use]
pub fn kind_word(kind: KindId) -> &'static str {
    match kind {
        KindId::Value => "value",
        KindId::ValueChange => "change",
        KindId::Average => "average",
        KindId::Top => "top",
        KindId::Bar => "bar",
        KindId::Line => "line",
        KindId::ActualVsGoal => "goal",
        KindId::Streak => "streak",
        KindId::Calendar => "calendar",
        KindId::Table => "table",
        KindId::Pie => "pie",
        KindId::Template => "template",
    }
}

/// Why a display type has no figure, for people; `None` when it has one.
#[must_use]
pub fn why_not(kind: KindId) -> Option<&'static str> {
    match kind {
        KindId::Table => Some("Tables can't be shown in a widget yet."),
        KindId::Pie => Some("Pie charts can't be shown in a widget yet."),
        KindId::Template => Some("Blocks with their own template can't be shown in a widget."),
        KindId::Value
        | KindId::ValueChange
        | KindId::Average
        | KindId::Top
        | KindId::Bar
        | KindId::Line
        | KindId::ActualVsGoal
        | KindId::Streak
        | KindId::Calendar => None,
    }
}

/// Whether a widget can show `body`: the word for its first display that has
/// a figure; or, when none has, the first display's word and why.
///
/// # Errors
/// The word and the reason, when no display has a figure.
pub fn shown_as(body: &BlockBody) -> Result<&'static str, (&'static str, &'static str)> {
    let kinds: Vec<KindId> = super::displays(body)
        .into_iter()
        .map(super::kind_of)
        .collect();
    match kinds.iter().find(|kind| why_not(**kind).is_none()) {
        Some(kind) => Ok(kind_word(*kind)),
        None => {
            let kind = kinds.first().copied().unwrap_or(KindId::Table);
            Err((kind_word(kind), why_not(kind).unwrap_or_default()))
        }
    }
}

/// A position kept to four places: far finer than a widget's pixels, and the
/// same bytes wherever it is computed.
pub(crate) fn place(value: f64) -> f64 {
    (value * 1e4).round() / 1e4
}

/// `part ÷ whole` as a position on a track, 0–1; `None` for a zero whole.
pub(crate) fn share(part: f64, whole: f64) -> Option<f64> {
    (whole != 0.0).then(|| place((part / whole).clamp(0.0, 1.0)))
}

/// A colour class as a figure's colour.
pub(super) fn color(class: &str) -> Color {
    theme::color(class)
}

/// The latest values, for a sparkline; none when there are too few to draw.
pub(super) fn spark(values: &[Dec]) -> Vec<f64> {
    spark_tail(values).iter().map(|v| px(*v)).collect()
}

/// The periods a sparkline shows: the latest twelve, or none under three.
pub(super) fn spark_tail(values: &[Dec]) -> &[Dec] {
    if values.len() < 3 {
        return &[];
    }
    &values[values.len().saturating_sub(12)..]
}

/// The frame's points.
pub(super) fn points(frame: &Frame) -> Vec<Point> {
    frame
        .points
        .iter()
        .map(|p| Point {
            key: p.key.clone(),
            tick: p.tick.clone(),
            label: p.label.clone(),
            day: p.start.map(super::dates::Day::iso),
        })
        .collect()
}

/// The series as drawn (folded, coloured, accumulated).
pub(super) fn series(drawn: &[Series], fmt: &Fmt) -> Vec<Values> {
    drawn
        .iter()
        .map(|s| Values {
            name: s.name.clone(),
            label: s.label.clone(),
            color: color(&s.color),
            values: s.values.iter().map(|v| px(*v)).collect(),
            texts: s.values.iter().map(|v| fmt.exact(*v)).collect(),
        })
        .collect()
}

/// The axis as drawn.
pub(super) fn axis(ticks: &Ticks, fmt: &Fmt) -> Vec<Tick> {
    let compact = compact(ticks);
    ticks
        .values
        .iter()
        .map(|v| Tick {
            // 3 × 0.1 without its float noise.
            value: (v * 1e6).round() / 1e6,
            text: fmt.tick(*v, ticks.step, compact),
        })
        .collect()
}

/// The threshold as drawn.
pub(super) fn goal_line(value: Option<f64>, text: Option<&String>) -> Option<GoalLine> {
    Some(GoalLine {
        value: value?,
        text: text?.clone(),
    })
}
