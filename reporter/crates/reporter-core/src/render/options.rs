//! Each display type's options, typed.
//!
//! The grammar has already warned about unknown options and values that
//! don't fit their [`ValueKind`](crate::blocks::ValueKind); here a misfit
//! simply keeps the default, so it isn't reported twice. What only a typed
//! reading can see (a `count=0`, a `colors=` word that names no colour) is a
//! warning from here.

use ledgeline_core::Dec;

use crate::Warning;
use crate::blocks::{BlockKind, KindId, parse_bool};
use crate::grammar::Display;

/// Read access to one display block's options.
#[derive(Debug, Clone, Copy)]
pub struct Opts<'a> {
    display: Option<&'a Display>,
}

impl<'a> Opts<'a> {
    /// The options of `display` (none for a block with no display block).
    #[must_use]
    pub fn new(display: Option<&'a Display>) -> Self {
        Self { display }
    }

    /// The line the display type is on, for warnings.
    #[must_use]
    pub fn line(&self) -> Option<usize> {
        self.display.map(|d| d.line)
    }

    /// The line `key` was given on (else the type's line).
    #[must_use]
    pub fn line_of(&self, key: &str) -> Option<usize> {
        self.display
            .and_then(|d| d.options.iter().rev().find(|o| o.key == key))
            .map(|o| o.line)
            .or_else(|| self.line())
    }

    /// The raw value of `key`.
    #[must_use]
    pub fn raw(&self, key: &str) -> Option<&'a str> {
        self.display.and_then(|d| d.option(key))
    }

    /// A yes/no option; `default` when absent or not a boolean.
    #[must_use]
    pub fn flag(&self, key: &str, default: bool) -> bool {
        self.raw(key).and_then(parse_bool).unwrap_or(default)
    }

    /// A whole number.
    #[must_use]
    pub fn count(&self, key: &str) -> Option<usize> {
        self.raw(key).and_then(|v| v.parse().ok())
    }

    /// A decimal number, exact.
    #[must_use]
    pub fn number(&self, key: &str) -> Option<Dec> {
        self.raw(key)
            .filter(|v| crate::blocks::ValueKind::Number.check(v).is_ok())
            .and_then(|v| Dec::parse(v, '.').ok())
    }

    /// One of `words` (returned as the canonical spelling), any case.
    #[must_use]
    pub fn choice(&self, key: &str, words: &[&'static str]) -> Option<&'static str> {
        let value = self.raw(key)?;
        words
            .iter()
            .copied()
            .find(|w| w.eq_ignore_ascii_case(value))
    }
}

/// `better=`: which direction is good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    /// More is better (runs, savings, income).
    Up,
    /// Less is better (spending, weight).
    Down,
}

impl Better {
    /// `up` / `down`.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        if word.eq_ignore_ascii_case("up") {
            Some(Self::Up)
        } else if word.eq_ignore_ascii_case("down") {
            Some(Self::Down)
        } else {
            None
        }
    }
}

/// `format=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NumberFormat {
    /// The commodity's own style.
    #[default]
    Number,
    /// Hours shown as `1h 30m`.
    Duration,
    /// The number with a `%` (hledger's `-%` values are already percents).
    Percent,
}

/// `legend=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Legend {
    /// Below the chart when there are two or more series (the default).
    #[default]
    Auto,
    /// Never.
    Off,
    /// Below the chart.
    Bottom,
    /// To the right of the chart.
    Right,
}

/// `labels=`: direct value labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Labels {
    /// Selective: line ends, a lone series' bars when there are few.
    #[default]
    Auto,
    /// Wherever a label fits.
    On,
    /// None.
    Off,
}

/// A colour a `colors=` word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorChoice {
    /// Categorical slot (0-based).
    Slot(usize),
    /// A named role: `other`, `in`, `out`.
    Named(&'static str),
}

/// Options every type takes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Common {
    /// `title=`.
    pub title: Option<String>,
    /// `height=` in px (clamped to 60–1200).
    pub height: Option<u32>,
    /// `colors=`: per series, in order.
    pub colors: Vec<ColorChoice>,
    /// `legend=`.
    pub legend: Legend,
    /// `labels=`.
    pub labels: Labels,
    /// `format=`.
    pub format: NumberFormat,
    /// `precision=`: decimals shown.
    pub precision: Option<u32>,
    /// `unit=`: the word after the number, in place of the commodity's name
    /// (agreeing with the number: `1 cloner`, `33 cloners`).
    pub unit: Option<String>,
    /// `commodity=`: which commodity to show (it picks; `unit=` renames).
    pub commodity: Option<String>,
    /// `invert=`: flip signs (income shown positive).
    pub invert: bool,
    /// `limit=`: at most this many rows (the rest fold into "(other)").
    pub limit: Option<usize>,
}

impl Common {
    /// Read the common options.
    #[must_use]
    pub fn parse(o: &Opts<'_>, warnings: &mut Vec<Warning>) -> Self {
        let height = o.raw("height").and_then(|raw| {
            let digits = raw.trim().trim_end_matches("px");
            match digits.parse::<u32>() {
                Ok(h) => Some(h.clamp(60, 1200)),
                Err(_) => {
                    warnings.push(Warning::new(
                        o.line_of("height"),
                        format!("`height={raw}`: expected a number of pixels"),
                    ));
                    None
                }
            }
        });
        let colors = o
            .raw("colors")
            .map(|raw| parse_colors(raw, o.line_of("colors"), warnings))
            .unwrap_or_default();
        let legend = match o.raw("legend") {
            Some(v) if v.eq_ignore_ascii_case("bottom") => Legend::Bottom,
            Some(v) if v.eq_ignore_ascii_case("right") => Legend::Right,
            Some(v) => match parse_bool(v) {
                Some(true) => Legend::Bottom,
                Some(false) => Legend::Off,
                None => Legend::Auto,
            },
            None => Legend::Auto,
        };
        let labels = match o.raw("labels").and_then(parse_bool) {
            Some(true) => Labels::On,
            Some(false) => Labels::Off,
            None => Labels::Auto,
        };
        let format = match o.choice("format", &["number", "duration", "percent"]) {
            Some("duration") => NumberFormat::Duration,
            Some("percent") => NumberFormat::Percent,
            _ => NumberFormat::Number,
        };
        let precision = o
            .count("precision")
            .map(|p| u32::try_from(p.min(8)).unwrap_or(8));
        let limit = o.count("limit").and_then(|l| {
            if l == 0 {
                warnings.push(Warning::new(
                    o.line_of("limit"),
                    "`limit=0` shows nothing; ignored",
                ));
                None
            } else {
                Some(l)
            }
        });
        Self {
            title: o.raw("title").map(str::to_string),
            height,
            colors,
            legend,
            labels,
            format,
            precision,
            unit: o.raw("unit").filter(|u| !u.is_empty()).map(str::to_string),
            commodity: o.raw("commodity").map(str::to_string),
            invert: o.flag("invert", false),
            limit,
        }
    }
}

/// `colors=3 1 other`: slot numbers (1-based) and role names, separated by
/// spaces or commas. Raw colour values are not taken: a report's colours
/// follow the theme.
fn parse_colors(raw: &str, line: Option<usize>, warnings: &mut Vec<Warning>) -> Vec<ColorChoice> {
    raw.split([' ', ','])
        .filter(|w| !w.is_empty())
        .filter_map(|word| {
            let choice = match word.to_ascii_lowercase().as_str() {
                "other" => Some(ColorChoice::Named("ot")),
                "in" => Some(ColorChoice::Named("in")),
                "out" => Some(ColorChoice::Named("out")),
                digits => digits
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=super::theme::SLOTS).contains(n))
                    .map(|n| ColorChoice::Slot(n - 1)),
            };
            if choice.is_none() {
                warnings.push(Warning::new(
                    line,
                    format!(
                        "`colors`: `{word}` is not a colour; use slot numbers 1–{} or other, in, out",
                        super::theme::SLOTS
                    ),
                ));
            }
            choice
        })
        .collect()
}

/// `Table`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOptions {
    /// `totals=`: show the totals rows (default yes).
    pub totals: bool,
    /// `transpose=`: rows become columns.
    pub transpose: bool,
    /// `group=`: a detail report's rows grouped by this field, with
    /// subtotals ([`crate::DataTable::grouped`]).
    pub group: Option<String>,
}

/// `Value`'s `of=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValueOf {
    /// The latest period (default).
    #[default]
    Last,
    /// The sum over the periods.
    Total,
    /// The mean per period.
    Average,
    /// The first period.
    First,
}

/// `Value`'s options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ValueOptions {
    /// `of=`.
    pub of: ValueOf,
    /// `goal=`.
    pub goal: Option<Dec>,
    /// `better=`.
    pub better: Option<Better>,
}

/// `ValueChange`'s `compare=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Compare {
    /// The period before the last (default).
    #[default]
    Previous,
    /// The same period a year earlier.
    YearAgo,
}

/// `ValueChange`'s `show=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShowChange {
    /// The difference.
    Abs,
    /// The percentage.
    Pct,
    /// Both (default).
    #[default]
    Both,
}

/// `ValueChange`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChangeOptions {
    /// `compare=`.
    pub compare: Compare,
    /// `show=`.
    pub show: ShowChange,
    /// `better=`.
    pub better: Option<Better>,
}

/// `Average`'s `range=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AverageRange {
    /// Lowest to highest period (default).
    #[default]
    MinMax,
    /// 10th to 90th percentile.
    P10P90,
}

/// `Average`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AverageOptions {
    /// `range=`.
    pub range: AverageRange,
    /// `skip-empty=yes`: periods with nothing recorded don't count.
    pub skip_empty: bool,
}

/// `Top`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopOptions {
    /// `count=` (default 5).
    pub count: usize,
    /// `by=last`: rank by the latest period instead of the total.
    pub by_last: bool,
    /// `others=`: add an "(other)" bar for the rest.
    pub others: bool,
}

/// `Bar`'s options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BarOptions {
    /// `stacked=`.
    pub stacked: bool,
    /// `horizontal=`.
    pub horizontal: bool,
    /// `goal-line=`.
    pub goal_line: Option<Dec>,
}

/// `Line`'s options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineOptions {
    /// `area=`.
    pub area: bool,
    /// `cumulative=`.
    pub cumulative: bool,
    /// `points=`.
    pub points: bool,
    /// `goal-line=`.
    pub goal_line: Option<Dec>,
}

/// `Pie`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieOptions {
    /// `donut=`.
    pub donut: bool,
    /// `others-after=` (default 7): slices past this many fold into "(other)".
    pub others_after: usize,
}

/// `ActualVsGoal`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalOptions {
    /// `pace=` (default yes).
    pub pace: bool,
    /// `better=`: overrides each account's direction.
    pub better: Option<Better>,
    /// `span=all`: every column summed, not only the current one.
    pub span_all: bool,
}

/// `Streak`'s `of=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreakOf {
    /// A period counts when its value isn't zero (default).
    #[default]
    Nonzero,
    /// A period counts when it meets its `~` goal; periods with no goal
    /// (rest days) are skipped.
    Goal,
}

/// `Streak`'s `show=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreakShow {
    /// The current streak (default).
    #[default]
    Current,
    /// The best streak.
    Best,
    /// Both.
    Both,
}

/// `Streak`'s options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreakOptions {
    /// `of=`.
    pub of: StreakOf,
    /// `show=`.
    pub show: StreakShow,
    /// `score=`: Loop-style habit strength.
    pub score: bool,
}

/// `Calendar`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarOptions {
    /// `weeks=` (default 26, 1–53).
    pub weeks: usize,
    /// `goal=`: a day meeting it is full colour.
    pub goal: Option<Dec>,
    /// `week-start=sunday` (default Monday).
    pub sunday_first: bool,
}

/// `Template`'s options; the rest of the display's options go to the template.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TemplateOptions {
    /// `file=`.
    pub file: Option<String>,
}

/// A display's own options, typed by its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KindOptions {
    /// `Table`.
    Table(TableOptions),
    /// `Value`.
    Value(ValueOptions),
    /// `ValueChange`.
    ValueChange(ChangeOptions),
    /// `Average`.
    Average(AverageOptions),
    /// `Top`.
    Top(TopOptions),
    /// `Bar`.
    Bar(BarOptions),
    /// `Line`.
    Line(LineOptions),
    /// `Pie`.
    Pie(PieOptions),
    /// `ActualVsGoal`.
    ActualVsGoal(GoalOptions),
    /// `Streak`.
    Streak(StreakOptions),
    /// `Calendar`.
    Calendar(CalendarOptions),
    /// `Template`.
    Template(TemplateOptions),
}

/// One display's options, typed: the common ones and its kind's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Options every type takes.
    pub common: Common,
    /// The kind's own.
    pub kind: KindOptions,
}

impl Options {
    /// Validate `display`'s options as `kind`'s (a missing display block is
    /// the table with its defaults).
    #[must_use]
    pub fn parse(kind: &BlockKind, display: Option<&Display>, warnings: &mut Vec<Warning>) -> Self {
        let o = Opts::new(display);
        let common = Common::parse(&o, warnings);
        let better = o.choice("better", &["up", "down"]).and_then(Better::parse);
        let kind = match kind.id {
            KindId::Table => KindOptions::Table(TableOptions {
                totals: o.flag("totals", true),
                transpose: o.flag("transpose", false),
                group: o
                    .raw("group")
                    .map(str::trim)
                    .filter(|g| !g.is_empty())
                    .map(str::to_string),
            }),
            KindId::Value => KindOptions::Value(ValueOptions {
                of: match o.choice("of", &["last", "total", "average", "first"]) {
                    Some("total") => ValueOf::Total,
                    Some("average") => ValueOf::Average,
                    Some("first") => ValueOf::First,
                    _ => ValueOf::Last,
                },
                goal: o.number("goal"),
                better,
            }),
            KindId::ValueChange => KindOptions::ValueChange(ChangeOptions {
                compare: match o.choice("compare", &["previous", "year-ago"]) {
                    Some("year-ago") => Compare::YearAgo,
                    _ => Compare::Previous,
                },
                show: match o.choice("show", &["abs", "pct", "both"]) {
                    Some("abs") => ShowChange::Abs,
                    Some("pct") => ShowChange::Pct,
                    _ => ShowChange::Both,
                },
                better,
            }),
            KindId::Average => KindOptions::Average(AverageOptions {
                range: match o.choice("range", &["minmax", "p10p90"]) {
                    Some("p10p90") => AverageRange::P10P90,
                    _ => AverageRange::MinMax,
                },
                skip_empty: o.flag("skip-empty", false),
            }),
            KindId::Top => KindOptions::Top(TopOptions {
                count: positive(&o, "count", 5, warnings),
                by_last: o.choice("by", &["total", "last"]) == Some("last"),
                others: o.flag("others", false),
            }),
            KindId::Bar => KindOptions::Bar(BarOptions {
                stacked: o.flag("stacked", false),
                horizontal: o.flag("horizontal", false),
                goal_line: o.number("goal-line"),
            }),
            KindId::Line => KindOptions::Line(LineOptions {
                area: o.flag("area", false),
                cumulative: o.flag("cumulative", false),
                points: o.flag("points", false),
                goal_line: o.number("goal-line"),
            }),
            KindId::Pie => KindOptions::Pie(PieOptions {
                donut: o.flag("donut", false),
                others_after: positive(&o, "others-after", 7, warnings),
            }),
            KindId::ActualVsGoal => KindOptions::ActualVsGoal(GoalOptions {
                pace: o.flag("pace", true),
                better,
                span_all: o.choice("span", &["current", "all"]) == Some("all"),
            }),
            KindId::Streak => KindOptions::Streak(StreakOptions {
                of: match o.choice("of", &["nonzero", "goal"]) {
                    Some("goal") => StreakOf::Goal,
                    _ => StreakOf::Nonzero,
                },
                show: match o.choice("show", &["current", "best", "both"]) {
                    Some("best") => StreakShow::Best,
                    Some("both") => StreakShow::Both,
                    _ => StreakShow::Current,
                },
                score: o.flag("score", false),
            }),
            KindId::Calendar => {
                let weeks = positive(&o, "weeks", 26, warnings);
                if weeks > 53 {
                    warnings.push(Warning::new(
                        o.line_of("weeks"),
                        format!("`weeks={weeks}`: at most 53 are shown"),
                    ));
                }
                KindOptions::Calendar(CalendarOptions {
                    weeks: weeks.min(53),
                    goal: o.number("goal"),
                    sunday_first: o.choice("week-start", &["monday", "sunday"]) == Some("sunday"),
                })
            }
            KindId::Template => KindOptions::Template(TemplateOptions {
                file: o.raw("file").map(str::to_string),
            }),
        };
        Self { common, kind }
    }
}

/// A whole-number option that must be at least 1.
fn positive(o: &Opts<'_>, key: &str, default: usize, warnings: &mut Vec<Warning>) -> usize {
    match o.count(key) {
        Some(0) => {
            warnings.push(Warning::new(
                o.line_of(key),
                format!("`{key}=0` shows nothing; using {default}"),
            ));
            default
        }
        Some(n) => n,
        None => default,
    }
}
