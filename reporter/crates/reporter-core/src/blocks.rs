//! The display types a `ledgeline-report` block can ask for (plan 57 §2) and
//! the options each one takes.
//!
//! Plan 57 §11 makes every built-in type a [`BlockKind`] in one registry that
//! the grammar, the editor's forms, the renderer and the CLI all read. A kind
//! holds its schema (names, options and value kinds), which is what the
//! grammar needs to warn about unknown types and options, and its [`KindId`],
//! which [`crate::render`] dispatches on to turn the options into that kind's
//! typed options and draw it.
//!
//! Unknown things are warnings, never errors: a report written for a newer
//! Reporter still shows, as a table, in an older one.

/// The kind of value an option takes. [`ValueKind::check`] says whether a
/// value fits; a misfit is a warning on the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// `yes`/`no`/`true`/`false`, any case. A bare option (`stacked`) is `yes`.
    Bool,
    /// A whole number, 0 or more.
    Count,
    /// A decimal number, possibly negative (`goal=60`, `goal-line=-12.5`).
    Number,
    /// Free text (`title`, `unit`, `colors`).
    Text,
    /// One of a fixed set of words, any case.
    Choice(&'static [&'static str]),
    /// A boolean or one of a few more words (`legend=yes|no|bottom|right`).
    BoolOr(&'static [&'static str]),
}

impl ValueKind {
    /// Whether `value` fits; `Err` says what was expected.
    ///
    /// # Errors
    /// A message for the author when the value doesn't fit.
    pub fn check(&self, value: &str) -> Result<(), String> {
        let ok = match self {
            Self::Bool => parse_bool(value).is_some(),
            Self::Count => !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
            Self::Number => is_number(value),
            Self::Text => true,
            Self::Choice(words) => words.iter().any(|w| w.eq_ignore_ascii_case(value)),
            Self::BoolOr(words) => {
                parse_bool(value).is_some() || words.iter().any(|w| w.eq_ignore_ascii_case(value))
            }
        };
        if ok {
            Ok(())
        } else {
            Err(format!("expected {}", self.describe()))
        }
    }

    /// What the kind accepts, for messages and the editor.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Bool => "yes or no".to_string(),
            Self::Count => "a whole number".to_string(),
            Self::Number => "a number".to_string(),
            Self::Text => "text".to_string(),
            Self::Choice(words) => words.join(", "),
            Self::BoolOr(words) => format!("yes, no, {}", words.join(", ")),
        }
    }
}

/// `yes`/`true` → `true`, `no`/`false` → `false`, any case; else `None`.
#[must_use]
pub fn parse_bool(value: &str) -> Option<bool> {
    ["yes", "true"]
        .iter()
        .any(|w| w.eq_ignore_ascii_case(value))
        .then_some(true)
        .or_else(|| {
            ["no", "false"]
                .iter()
                .any(|w| w.eq_ignore_ascii_case(value))
                .then_some(false)
        })
}

/// A plain decimal: optional `-`, digits, optional `.digits`. No exponent,
/// no `inf`/`nan` (which `f64::from_str` would take).
fn is_number(value: &str) -> bool {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    !whole.is_empty()
        && digits(whole)
        && digits(fraction)
        && !(unsigned.contains('.') && fraction.is_empty())
}

/// One option a display type takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionDef {
    /// Its name, lower case, as written in `name=value`.
    pub name: &'static str,
    /// The values it takes.
    pub kind: ValueKind,
}

const fn opt(name: &'static str, kind: ValueKind) -> OptionDef {
    OptionDef { name, kind }
}

/// `fill=yes`: the chart grows to the height its dashboard cell has to
/// spare (the page measures the cell and asks again; never stretched).
pub const FILL_OPTION: &str = "fill";

/// The option every display block takes that isn't about display: `id=`
/// pins the block id (plan 57 §2). Validated by the grammar, not here.
pub const ID_OPTION: &str = "id";

/// Options every type takes (plan 57 §2 "Common options"), plus [`ID_OPTION`].
pub const COMMON_OPTIONS: &[OptionDef] = &[
    opt(ID_OPTION, ValueKind::Text),
    opt("title", ValueKind::Text),
    opt("height", ValueKind::Text),
    opt("colors", ValueKind::Text),
    opt("legend", ValueKind::BoolOr(&["bottom", "right"])),
    opt("labels", ValueKind::Bool),
    opt(
        "format",
        ValueKind::Choice(&["number", "duration", "percent"]),
    ),
    opt("precision", ValueKind::Count),
    opt("unit", ValueKind::Text),
    opt("commodity", ValueKind::Text),
    opt("invert", ValueKind::Bool),
    opt("limit", ValueKind::Count),
    opt(FILL_OPTION, ValueKind::Bool),
];

/// What an option does, in a line, for the block editor's form (and the
/// assistant's docs): the common options and the ones whose name alone
/// doesn't say. `None`: the name says enough.
#[must_use]
pub fn option_help(name: &str) -> Option<&'static str> {
    Some(match name {
        "title" => "The heading over the chart",
        "height" => "The chart's height in pixels",
        "colors" => {
            "Series colours in order: palette slots 1–14, or other, in, out (colors=3,1,other)"
        }
        "legend" => "Show the series names: yes, no, bottom or right",
        "labels" => "Print each value on its mark",
        "format" => "number, duration (hours as 1h 30m) or percent",
        "precision" => "Decimal places shown",
        "unit" => {
            "The word after the number, in place of the journal's commodity (cloners); it agrees with the number"
        }
        "commodity" => {
            "Which commodity to show when the data has several (USD, mi); it doesn't rename it — that's unit"
        }
        "invert" => "Flip the signs (income and liabilities show positive)",
        "limit" => "At most this many series; the rest are left out",
        "fill" => {
            "In a dashboard, grow the chart to the height its cell has to spare (for a big pie, or height= for a fixed size)"
        }
        "of" => "Which number: the last period, the first, the total or the average",
        "goal" => "A target to measure against",
        "better" => "Which way is good: up or down",
        "compare" => "Against the previous period or the same one a year ago",
        "show" => "The change as an amount, a percentage or both",
        "totals" => "Add a totals row",
        "transpose" => "Swap rows and columns",
        "group" => {
            "Group a register's or print's rows by account, payee, description, date, month, year or code, with subtotals"
        }
        "goal-line" => "Draw a line at this value",
        "cumulative" => "Add up the periods as it goes (a running total)",
        _ => return None,
    })
}

/// Which built-in display a [`BlockKind`] is: what [`crate::render`]
/// dispatches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KindId {
    /// The table itself (markdown / HTML, no SVG).
    Table,
    /// A stat tile: one number.
    Value,
    /// A stat tile: the latest number against an earlier one.
    ValueChange,
    /// A stat tile: the mean of the periods on their range.
    Average,
    /// Ranked horizontal bars of the rows.
    Top,
    /// Columns or bars: periods × rows.
    Bar,
    /// Lines: periods × rows.
    Line,
    /// Part-to-whole of the row totals.
    Pie,
    /// Budget bars with a goal marker and a pace tick.
    ActualVsGoal,
    /// Consecutive done periods.
    Streak,
    /// A day heatmap.
    Calendar,
    /// A user template (§11); a stub until template blocks land.
    Template,
}

/// A display type: its name and its own options (plan 57 §2 table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockKind {
    /// Which built-in it is.
    pub id: KindId,
    /// Its name as the docs spell it (`ActualVsGoal`). Matched in any case.
    pub name: &'static str,
    /// Options only this type takes, beside [`COMMON_OPTIONS`].
    pub options: &'static [OptionDef],
    /// Whether options outside the schema are fine. A `Template` block passes
    /// its own options to its template, so they can't be known here.
    pub open_options: bool,
    /// Which of [`COMMON_OPTIONS`] it reads; `None`: all of them. A table
    /// has no legend, colours or height, so the editor doesn't offer them
    /// and the grammar warns about them.
    pub common: Option<&'static [&'static str]>,
}

impl BlockKind {
    /// The option called `name` (lower case), its own or a common one.
    #[must_use]
    pub fn option(&self, name: &str) -> Option<&'static OptionDef> {
        self.options
            .iter()
            .chain(COMMON_OPTIONS.iter().filter(|o| self.takes_common(o.name)))
            .find(|o| o.name == name)
    }

    /// Whether it reads the common option `name` (`id=` always).
    #[must_use]
    pub fn takes_common(&self, name: &str) -> bool {
        name == ID_OPTION || self.common.is_none_or(|names| names.contains(&name))
    }
}

const fn kind(id: KindId, name: &'static str, options: &'static [OptionDef]) -> BlockKind {
    BlockKind {
        id,
        name,
        options,
        open_options: false,
        common: None,
    }
}

/// The table a block shows when it has no display block.
pub const TABLE: &BlockKind = &KINDS[0];

/// Every v1 display type (plan 57 §2).
pub const KINDS: &[BlockKind] = &[
    BlockKind {
        id: KindId::Table,
        name: "Table",
        options: &[
            opt("totals", ValueKind::Bool),
            opt("transpose", ValueKind::Bool),
            opt("group", ValueKind::Text),
        ],
        open_options: false,
        // The HTML table draws the table as it is: no chart options.
        common: Some(&[]),
    },
    kind(
        KindId::Value,
        "Value",
        &[
            opt(
                "of",
                ValueKind::Choice(&["last", "total", "average", "first"]),
            ),
            opt("goal", ValueKind::Number),
            opt("better", ValueKind::Choice(&["up", "down"])),
        ],
    ),
    kind(
        KindId::ValueChange,
        "ValueChange",
        &[
            opt("compare", ValueKind::Choice(&["previous", "year-ago"])),
            opt("show", ValueKind::Choice(&["abs", "pct", "both"])),
            opt("better", ValueKind::Choice(&["up", "down"])),
        ],
    ),
    kind(
        KindId::Average,
        "Average",
        &[opt("range", ValueKind::Choice(&["minmax", "p10p90"]))],
    ),
    kind(
        KindId::Top,
        "Top",
        &[
            opt("count", ValueKind::Count),
            opt("by", ValueKind::Choice(&["total", "last"])),
            opt("others", ValueKind::Bool),
        ],
    ),
    kind(
        KindId::Bar,
        "Bar",
        &[
            opt("stacked", ValueKind::Bool),
            opt("horizontal", ValueKind::Bool),
            opt("goal-line", ValueKind::Number),
        ],
    ),
    kind(
        KindId::Line,
        "Line",
        &[
            opt("area", ValueKind::Bool),
            opt("cumulative", ValueKind::Bool),
            opt("points", ValueKind::Bool),
            opt("goal-line", ValueKind::Number),
        ],
    ),
    kind(
        KindId::Pie,
        "Pie",
        &[
            opt("donut", ValueKind::Bool),
            opt("others-after", ValueKind::Count),
        ],
    ),
    kind(
        KindId::ActualVsGoal,
        "ActualVsGoal",
        &[
            opt("pace", ValueKind::Bool),
            opt("better", ValueKind::Choice(&["up", "down"])),
            opt("span", ValueKind::Choice(&["current", "all"])),
        ],
    ),
    kind(
        KindId::Streak,
        "Streak",
        &[
            opt("of", ValueKind::Choice(&["nonzero", "goal"])),
            opt("show", ValueKind::Choice(&["current", "best", "both"])),
            opt("score", ValueKind::Bool),
        ],
    ),
    kind(
        KindId::Calendar,
        "Calendar",
        &[
            opt("weeks", ValueKind::Count),
            opt("goal", ValueKind::Number),
            opt("week-start", ValueKind::Choice(&["monday", "sunday"])),
        ],
    ),
    BlockKind {
        id: KindId::Template,
        name: "Template",
        options: &[opt("file", ValueKind::Text)],
        open_options: true,
        common: None,
    },
];

/// The display type called `name`, in any case.
#[must_use]
pub fn lookup(name: &str) -> Option<&'static BlockKind> {
    KINDS.iter().find(|k| k.name.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_ignores_case() {
        assert_eq!(lookup("actualvsgoal").map(|k| k.name), Some("ActualVsGoal"));
        assert_eq!(lookup("PIE").map(|k| k.name), Some("Pie"));
        assert_eq!(lookup("Sparkline"), None);
        assert_eq!(TABLE.name, "Table");
    }

    #[test]
    fn options_include_the_common_ones() {
        let bar = lookup("bar").unwrap();
        assert!(bar.option("stacked").is_some());
        assert!(bar.option("title").is_some());
        assert!(bar.option("id").is_some());
        assert!(bar.option("donut").is_none());
        let goal = lookup("ActualVsGoal").unwrap();
        assert_eq!(
            goal.option("span").map(|o| o.kind),
            Some(ValueKind::Choice(&["current", "all"]))
        );
    }

    #[test]
    fn names_are_unique_and_option_names_lower_case() {
        for (i, k) in KINDS.iter().enumerate() {
            assert!(
                KINDS[i + 1..]
                    .iter()
                    .all(|o| !o.name.eq_ignore_ascii_case(k.name))
            );
            for o in k.options.iter().chain(COMMON_OPTIONS) {
                assert_eq!(o.name, o.name.to_ascii_lowercase());
            }
        }
    }

    #[test]
    fn value_kinds() {
        assert!(ValueKind::Bool.check("YES").is_ok());
        assert!(ValueKind::Bool.check("False").is_ok());
        assert!(ValueKind::Bool.check("maybe").is_err());
        assert!(ValueKind::Count.check("26").is_ok());
        assert!(ValueKind::Count.check("-1").is_err());
        assert!(ValueKind::Count.check("").is_err());
        for good in ["60", "-12.5", "0.25"] {
            assert!(ValueKind::Number.check(good).is_ok(), "{good}");
        }
        for bad in ["", "1.", ".5", "1e3", "inf", "NaN", "-", "1.2.3"] {
            assert!(ValueKind::Number.check(bad).is_err(), "{bad}");
        }
        assert!(lookup("table").unwrap().option("legend").is_none());
        assert!(lookup("table").unwrap().option("id").is_some());
        let legend = lookup("bar").unwrap().option("legend").unwrap();
        assert!(legend.kind.check("Bottom").is_ok());
        assert!(legend.kind.check("no").is_ok());
        assert!(legend.kind.check("top").is_err());
    }
}
