//! hledger's smart dates and period expressions, as the report flags
//! (`-b`, `-e`, `-p`, `--today`, `--forecast=`) and `date:` queries read them.
//!
//! "Today" is always the caller's: nothing here reads a clock. Every form
//! below was checked against hledger 2.0.99 with `--today 2026-12-07` (a
//! Monday); see `tests::smart_dates_read_as_hledger_reads_them`.
//!
//! # Smart dates
//!
//! A smart date names a span; as a bound (`-b`, `-e`, `from`, `to`) it means
//! the span's first day, and every end is exclusive.
//!
//! - Absolute: `2026`, `2026-03`, `2026-03-05` (`-`, `/`, `.` separate, and a
//!   month or day may have one digit), `202603`, `20260305`, `2026q2`.
//! - `today`, `yesterday`, `tomorrow`.
//! - `this|last|next day|week|month|quarter|year`, with or without the space
//!   (`thismonth`). Weeks start on Monday.
//! - `N units ago`, `N units ahead`, `in N units`: the whole unit `N` units
//!   away (`2 months ago` is all of that month, `3 weeks ago` that week).
//! - `qN` (that quarter of today's year), a month name (`oct`, `october`: that
//!   month of today's year), `M/D` (that day of today's year), a bare day
//!   number (that day of today's month).
//!
//! Refused, though hledger reads them: `last|this|next WEEKDAY` and
//! `last|this|next MONTHNAME`, whose "previous or next occurrence" rule
//! depends on where today falls; years of more than four digits.
//!
//! # Period expressions
//!
//! `[INTERVAL] [in] [PERIOD]`, where PERIOD is one smart date (its whole
//! span), `D1..D2`, `D1-D2`, `D1 to D2`, `D1 .. D2`, `D1 - D2`,
//! `from|since D [to D2]`, or `to|until D` (an end with no start).
//! `in` takes one date only, `until` only starts the expression (hledger
//! rejects `from D until D2`), and two dates side by side aren't a range.
//!
//! The interval is `daily` … `yearly`, `biweekly`, `fortnightly`,
//! `bimonthly`, `every [N] day(s)|week(s)|month(s)|quarter(s)|year(s)`, or
//! one on a custom day: `every 15th day [of month]`, `every 2nd monday [of
//! month]`, `every 11/29` or `every 29th nov`, `every tue`, `every
//! mon,wed,fri`, `every weekday`, `every weekendday`.
//!
//! # Where columns start
//!
//! [`ReportInterval::first_boundary`] and [`ReportInterval::boundary`] are
//! hledger's `splitSpanBoundaries`, each form by its own rule. A week, month,
//! quarter or year moves back to its natural start (Monday, the 1st) only when
//! the report's start was inferred; an explicit one is kept. `every 2nd
//! monday` moves back to the latest such day when inferred, forward to the
//! next one when explicit. `every 15th day` and `every 11/29` always move
//! forward, to the next such day on or after the start, so a report can begin
//! after the journal's first date or be empty. `every tue` and a list of
//! weekdays always move back, to the latest of the earliest weekday named.
//! hledger applies the start rule twice, which shows only when a fifth
//! weekday runs into the next month: `every 5th monday from 2026-01-01`
//! starts on 2026-03-02, not 2026-02-02 (checked with hledger 2.0.99).

use crate::model::{Anchor, PeriodExpr, PeriodKind};
use crate::parse::{absolute_date_span, interval_words};
use crate::reports::periods::{Interval, add_days, add_months, clamped_date, parts, weekday_of};

use super::OptionsError;

/// A span of days, `[start, end)`, ISO `YYYY-MM-DD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateSpan {
    /// The first day in it.
    pub start: String,
    /// The first day after it.
    pub end: String,
}

impl DateSpan {
    fn new(start: String, end: String) -> Self {
        Self { start, end }
    }
}

/// A report interval, in hledger's forms (its `Interval`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportInterval {
    /// `every` units per column: `-D/-W/-M/-Q/-Y`, `biweekly`, `every 2
    /// weeks`.
    Every {
        /// The unit.
        unit: Interval,
        /// How many units each column spans (1 for `-M`, 2 for `biweekly`).
        every: u32,
    },
    /// `every 15th day [of month]`: from that day of each month (the last
    /// day in a shorter month) to the next.
    MonthDay(u32),
    /// `every 2nd monday [of month]`: from that weekday of each month to the
    /// next. A fifth weekday a month lacks falls in the next month.
    NthWeekdayOfMonth {
        /// 1 to 5.
        nth: u32,
        /// ISO weekday, 1 = Monday.
        weekday: u32,
    },
    /// `every 11/29`, `every 29th nov`: from that day of each year to the
    /// next. A day past the month's end runs on into the next month.
    MonthAndDay {
        /// 1 to 12.
        month: u32,
        /// 1 to 31.
        day: u32,
    },
    /// `every tue`, `every mon,fri`, `every weekday`: a column from each of
    /// these weekdays to the next. A bit per ISO weekday, bit 0 = Monday;
    /// never zero.
    DaysOfWeek(u8),
}

impl ReportInterval {
    /// One unit per column, as `-D/-W/-M/-Q/-Y` set.
    #[must_use]
    pub const fn one(unit: Interval) -> Self {
        Self::Every { unit, every: 1 }
    }

    /// The interval a period expression's words give.
    pub(crate) fn of_kind(kind: PeriodKind) -> Option<Self> {
        Some(match kind {
            PeriodKind::Every { unit, multiplier } => Self::Every {
                unit: interval_of(unit),
                every: multiplier,
            },
            PeriodKind::Anchored { anchor, .. } => match anchor {
                Anchor::DayOfMonth(day) => Self::MonthDay(day),
                Anchor::NthWeekday { nth, weekday } => Self::NthWeekdayOfMonth { nth, weekday },
                Anchor::Weekday(weekday) => Self::DaysOfWeek(1 << (weekday.clamp(1, 7) - 1)),
                Anchor::Weekdays(mask) => Self::DaysOfWeek(mask & 0b111_1111),
            },
            PeriodKind::Annual { month, day } => Self::MonthAndDay { month, day },
            PeriodKind::Once | PeriodKind::Unsupported => return None,
        })
        .filter(|interval| *interval != Self::DaysOfWeek(0))
    }

    /// The first column's start for a report starting on `date`: hledger's
    /// start rule for this form, applied twice as hledger applies it (see
    /// the module docs). `adjust` is whether the start was inferred rather
    /// than given.
    #[must_use]
    pub fn first_boundary(&self, date: &str, adjust: bool) -> String {
        self.start(&self.start(date, adjust), adjust)
    }

    /// hledger's start rule for this form, once.
    pub(crate) fn start(&self, date: &str, adjust: bool) -> String {
        match *self {
            Self::Every { unit, .. } if adjust => align(date, unit),
            Self::Every { .. } => date.to_string(),
            Self::NthWeekdayOfMonth { nth, weekday } if adjust => {
                prev_nth_weekday_of_month(nth, weekday, date)
            }
            Self::NthWeekdayOfMonth { nth, weekday } => {
                next_nth_weekday_of_month(nth, weekday, date)
            }
            Self::MonthDay(day) => next_day_of_month(day, date),
            Self::MonthAndDay { month, day } => next_month_and_day(month, day, date),
            Self::DaysOfWeek(mask) => weekday_containing(lead_weekday(mask), date),
        }
    }

    /// The `k`th column boundary after `first`, the first column's start
    /// (`k = 0` is `first` itself). Each is counted from `first`, so a
    /// month-end start keeps its day where it can (2026-01-31, 02-28, 03-31).
    #[must_use]
    pub fn boundary(&self, first: &str, k: i64) -> String {
        match *self {
            Self::Every { unit, every } => step(first, unit, k * i64::from(every)),
            Self::NthWeekdayOfMonth { .. } if k == 0 => first.to_string(),
            Self::NthWeekdayOfMonth { nth, weekday } => {
                advance_to_nth_weekday(nth, weekday, &month_start(&add_months(first, k)))
            }
            Self::MonthDay(day) => {
                let (year, month, _) = parts(&add_months(first, k));
                clamped_date(year, month, i64::from(day))
            }
            Self::MonthAndDay { .. } => add_months(first, 12 * k),
            Self::DaysOfWeek(mask) => {
                let lead = lead_weekday(mask);
                let offsets: Vec<i64> = (1..=7_i64)
                    .filter(|weekday| mask & (1 << (weekday - 1)) != 0)
                    .map(|weekday| weekday - lead)
                    .collect();
                let per_week = i64::try_from(offsets.len()).unwrap_or(1).max(1);
                let offset = offsets
                    .get(usize::try_from(k.rem_euclid(per_week)).unwrap_or(0))
                    .copied()
                    .unwrap_or(0);
                add_days(first, 7 * k.div_euclid(per_week) + offset)
            }
        }
    }
}

/// The earliest weekday in `mask` (1 = Monday): hledger sorts a weekday list,
/// and its first column starts on the first of them.
fn lead_weekday(mask: u8) -> i64 {
    (1..=7_i64)
        .find(|weekday| mask & (1 << (weekday - 1)) != 0)
        .unwrap_or(1)
}

fn month_start(date: &str) -> String {
    format!("{}-01", &date[..7])
}

/// The latest `weekday` on or before `date` (hledger's
/// `nthdayofweekcontaining`).
fn weekday_containing(weekday: i64, date: &str) -> String {
    let same_week = add_days(&align(date, Interval::Weekly), weekday - 1);
    if same_week.as_str() <= date {
        same_week
    } else {
        add_days(&same_week, -7)
    }
}

/// The `nth` `weekday` counted from `start`: the first such weekday on or
/// after it, then `nth - 1` weeks on (hledger's `advanceToNthWeekday`). A
/// fifth weekday can land in the next month.
fn advance_to_nth_weekday(nth: u32, weekday: u32, start: &str) -> String {
    let same_week = add_days(&align(start, Interval::Weekly), i64::from(weekday) - 1);
    let first = if same_week.as_str() < start {
        add_days(&same_week, 7)
    } else {
        same_week
    };
    add_days(&first, 7 * (i64::from(nth) - 1))
}

/// The `nth` `weekday` of `date`'s month if it is on or after `date`, else
/// of the next month (hledger's `nextNthWeekdayOfMonth`).
fn next_nth_weekday_of_month(nth: u32, weekday: u32, date: &str) -> String {
    let this_month = advance_to_nth_weekday(nth, weekday, &month_start(date));
    if this_month.as_str() >= date {
        this_month
    } else {
        advance_to_nth_weekday(nth, weekday, &month_start(&add_months(date, 1)))
    }
}

/// The `nth` `weekday` of `date`'s month if it is on or before `date`, else
/// of the month before (hledger's `prevNthWeekdayOfMonth`).
fn prev_nth_weekday_of_month(nth: u32, weekday: u32, date: &str) -> String {
    let this_month = advance_to_nth_weekday(nth, weekday, &month_start(date));
    if this_month.as_str() <= date {
        this_month
    } else {
        advance_to_nth_weekday(nth, weekday, &month_start(&add_months(date, -1)))
    }
}

/// Day `day` of `date`'s month (its last day if shorter) if it is on or
/// after `date`, else of the next month (hledger's `nextnthdayofmonth`).
fn next_day_of_month(day: u32, date: &str) -> String {
    let (year, month, _) = parts(date);
    let this_month = clamped_date(year, month, i64::from(day));
    if this_month.as_str() >= date {
        this_month
    } else {
        clamped_date(year, month + 1, i64::from(day))
    }
}

/// `month`/`day` of `date`'s year if it is on or after `date`, else of the
/// next year (hledger's `nextmonthandday`). The day is counted from the
/// month's 1st without clamping: `29th feb` in 2026 is March 1st.
fn next_month_and_day(month: u32, day: u32, date: &str) -> String {
    let (year, _, _) = parts(date);
    let in_year = |year: i64| {
        let first = add_months(&format!("{year:04}-01-01"), i64::from(month) - 1);
        add_days(&first, i64::from(day) - 1)
    };
    let this_year = in_year(year);
    if this_year.as_str() >= date {
        this_year
    } else {
        in_year(year + 1)
    }
}

/// What a period expression says: an interval and either bound, each
/// optional. `end` is exclusive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeriodParts {
    /// The report interval, when the expression starts with one.
    pub interval: Option<ReportInterval>,
    /// The first day, when the expression sets one.
    pub begin: Option<String>,
    /// The first day after, when the expression sets one.
    pub end: Option<String>,
}

/// The span of a smart date, `today` being the caller's.
///
/// # Errors
/// [`OptionsError`] naming the date.
pub fn smart_date(text: &str, today: &str) -> Result<DateSpan, OptionsError> {
    let lower = text.trim().to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    date_phrase(&words, today).ok_or_else(|| unreadable("date", text))
}

/// The first day of a smart date (`-b`, `-e`, `--today`).
///
/// # Errors
/// [`OptionsError`] naming the date.
pub fn smart_date_start(text: &str, today: &str) -> Result<String, OptionsError> {
    smart_date(text, today).map(|span| span.start)
}

/// Read a period expression (`-p`, `date:`), `today` being the caller's.
///
/// # Errors
/// [`OptionsError`] naming the expression when it can't be read.
pub fn period_expression(text: &str, today: &str) -> Result<PeriodParts, OptionsError> {
    let lower = text.trim().to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    // The interval half has no marker where it ends (`monthly 2026` vs
    // `every 2 weeks`), so every cut is tried, longest interval first.
    for cut in (0..=words.len()).rev() {
        let (head, tail) = words.split_at(cut);
        let interval = if head.is_empty() {
            None
        } else {
            match interval_words(head).and_then(ReportInterval::of_kind) {
                Some(interval) => Some(interval),
                None => continue,
            }
        };
        if let Some((begin, end)) = bounds(tail, today) {
            return Ok(PeriodParts {
                interval,
                begin,
                end,
            });
        }
    }
    Err(unreadable("period", text))
}

/// The forms a date may take, for messages.
const DATE_FORMS: &str = "YYYY, YYYY-MM, YYYY-MM-DD, YYYYqN, qN, a month name, M/D, today, \
                          yesterday, tomorrow, this/last/next day|week|month|quarter|year, \
                          this/last/next and a month or weekday name, N units ago|ahead, or in \
                          N units";

fn unreadable(what: &str, text: &str) -> OptionsError {
    if names_a_long_year(text) {
        // hledger reads years of any length; dates here are four-digit
        // years, and a later one would sort before them.
        return OptionsError::Unsupported(format!(
            "the {what} `{}`: years after 9999 aren't supported",
            text.escape_debug()
        ));
    }
    OptionsError::Unsupported(format!(
        "the {what} `{}` (write it as {DATE_FORMS})",
        text.escape_debug()
    ))
}

/// Whether a word of `text` starts with a year after 9999 (`10000`,
/// `12345-06-07`): five to seven digits, as an eight-digit run is a
/// `YYYYMMDD` date.
fn names_a_long_year(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (5..=7).contains(&digits) && word[..digits].parse::<u32>().is_ok_and(|year| year > 9999)
    })
}

const fn interval_of(unit: PeriodExpr) -> Interval {
    match unit {
        PeriodExpr::Daily => Interval::Daily,
        PeriodExpr::Weekly => Interval::Weekly,
        PeriodExpr::Monthly => Interval::Monthly,
        PeriodExpr::Quarterly => Interval::Quarterly,
        PeriodExpr::Yearly => Interval::Yearly,
    }
}

/// The bounds a PERIOD sets, `None` when it isn't one.
fn bounds(words: &[&str], today: &str) -> Option<(Option<String>, Option<String>)> {
    let is_to = |w: &str| matches!(w, "to" | ".." | "-");
    let start = |words: &[&str]| date_phrase(words, today).map(|span| span.start);
    if words.is_empty() {
        return Some((None, None));
    }
    // One date: its whole span. (`in 2 months` is a date itself, so this
    // comes before the `in D` form.)
    if let Some(span) = date_phrase(words, today) {
        return Some((Some(span.start), Some(span.end)));
    }
    match words {
        ["in", rest @ ..] => {
            let span = date_phrase(rest, today)?;
            Some((Some(span.start), Some(span.end)))
        }
        ["from" | "since", rest @ ..] => match rest.iter().position(|w| is_to(w)) {
            Some(at) => Some((Some(start(&rest[..at])?), Some(start(&rest[at + 1..])?))),
            None => match (start(rest), rest) {
                (Some(from), _) => Some((Some(from), None)),
                // `from D1..D2`: a joined range after `from`.
                (None, [one]) => joined(one, today).and_then(|(from, to)| Some((Some(from?), to))),
                (None, _) => None,
            },
        },
        ["to" | "until" | ".." | "-", rest @ ..] => Some((None, Some(start(rest)?))),
        [one] => joined(one, today),
        _ => {
            let at = words.iter().position(|w| is_to(w))?;
            Some((Some(start(&words[..at])?), Some(start(&words[at + 1..])?)))
        }
    }
}

/// One word holding a range: `D1..D2`, `D1..`, `..D2`, `D1-D2`, `D1-`.
fn joined(word: &str, today: &str) -> Option<(Option<String>, Option<String>)> {
    let start = |w: &str| single_word(w, today).map(|span| span.start);
    if let Some((from, to)) = word.split_once("..") {
        let from = (!from.is_empty()).then(|| start(from)).flatten();
        let to = (!to.is_empty()).then(|| start(to)).flatten();
        let wanted_from = !word.starts_with("..");
        let wanted_to = !word.ends_with("..");
        if (wanted_from && from.is_none()) || (wanted_to && to.is_none()) {
            return None;
        }
        return Some((from, to));
    }
    if let Some(from) = word.strip_suffix('-') {
        return start(from).map(|from| (Some(from), None));
    }
    // A dash between two dates. A lone day number after it is refused, as
    // hledger refuses `2026-13` ("more likely a mistyped date").
    word.match_indices('-').find_map(|(at, _)| {
        let (left, right) = (&word[..at], &word[at + 1..]);
        if right.bytes().all(|b| b.is_ascii_digit()) && right.len() <= 2 {
            return None;
        }
        Some((Some(start(left)?), Some(start(right)?)))
    })
}

/// A smart date written as one or more words.
fn date_phrase(words: &[&str], today: &str) -> Option<DateSpan> {
    match words {
        [one] => single_word(one, today),
        [which @ ("this" | "last" | "next"), unit] => match unit_of(unit) {
            Some(unit) => unit_span(unit, today, shift_of(which)),
            None => relative_name(which, unit, today),
        },
        [count, unit, direction @ ("ago" | "ahead")] => {
            let n = count_of(count)?;
            unit_span(
                unit_of(unit)?,
                today,
                if *direction == "ago" { -n } else { n },
            )
        }
        ["in", count, unit] => unit_span(unit_of(unit)?, today, count_of(count)?),
        _ => None,
    }
}

/// A smart date written as one word.
fn single_word(word: &str, today: &str) -> Option<DateSpan> {
    if let Some((start, end)) = absolute_date_span(word) {
        return Some(DateSpan::new(start, end));
    }
    match word {
        "today" => return unit_span(Interval::Daily, today, 0),
        "yesterday" => return unit_span(Interval::Daily, today, -1),
        "tomorrow" => return unit_span(Interval::Daily, today, 1),
        _ => {}
    }
    for which in ["this", "last", "next"] {
        if let Some(rest) = word.strip_prefix(which) {
            if let Some(unit) = unit_of(rest) {
                return unit_span(unit, today, shift_of(which));
            }
            if let Some(span) = relative_name(which, rest, today) {
                return Some(span);
            }
        }
    }
    let year = &today[..4];
    if let Some(quarter) = word.strip_prefix('q')
        && let [digit @ b'1'..=b'4'] = quarter.as_bytes()
    {
        let (start, end) = absolute_date_span(&format!("{year}q{}", char::from(*digit)))?;
        return Some(DateSpan::new(start, end));
    }
    if let Some(month) = month_number(word) {
        let (start, end) = absolute_date_span(&format!("{year}-{month:02}"))?;
        return Some(DateSpan::new(start, end));
    }
    if let Some((month, day)) = word.split_once('/') {
        if !short_number(month) || !short_number(day) {
            return None;
        }
        let (start, end) = absolute_date_span(&format!("{year}-{month}-{day}"))?;
        return Some(DateSpan::new(start, end));
    }
    if short_number(word) {
        let (start, end) = absolute_date_span(&format!("{}-{word}", &today[..7]))?;
        return Some(DateSpan::new(start, end));
    }
    None
}

/// `last`, `this` or `next` and a month or weekday name, as hledger reads
/// them. A month is that whole month: the last one before today's month, or
/// the next one after it. A weekday is that day: the last one before today,
/// or the next one after it, never today itself. `this` means next, for
/// both.
fn relative_name(which: &str, name: &str, today: &str) -> Option<DateSpan> {
    let forward = which != "last";
    if let Some(month) = month_number(name) {
        let (year, current, _) = parts(today);
        let month = i64::from(month);
        let year = match (forward, month.cmp(&current)) {
            (true, std::cmp::Ordering::Greater) | (false, std::cmp::Ordering::Less) => year,
            (true, _) => year + 1,
            (false, _) => year - 1,
        };
        let (start, end) = absolute_date_span(&format!("{year:04}-{month:02}"))?;
        return Some(DateSpan::new(start, end));
    }
    let target = i64::from(crate::parse::weekday_number(name)?);
    let current = weekday_of(today);
    let days = if forward {
        1 + (target - current - 1).rem_euclid(7)
    } else {
        -(1 + (current - target - 1).rem_euclid(7))
    };
    unit_span(Interval::Daily, today, days)
}

fn short_number(text: &str) -> bool {
    (1..=2).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn shift_of(which: &str) -> i64 {
    match which {
        "last" => -1,
        "next" => 1,
        _ => 0,
    }
}

/// A count of units: a whole number up to 10 000.
fn count_of(word: &str) -> Option<i64> {
    word.parse::<i64>()
        .ok()
        .filter(|n| (0..=10_000).contains(n))
}

fn unit_of(word: &str) -> Option<Interval> {
    Some(match word.strip_suffix('s').unwrap_or(word) {
        "day" => Interval::Daily,
        "week" => Interval::Weekly,
        "month" => Interval::Monthly,
        "quarter" => Interval::Quarterly,
        "year" => Interval::Yearly,
        _ => return None,
    })
}

fn month_number(word: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    MONTHS
        .iter()
        .zip(1..)
        .find(|(name, _)| word == **name || (word.len() == 3 && name.starts_with(word)))
        .map(|(_, n)| n)
}

/// The unit containing `date`, shifted by `n` units.
fn unit_span(unit: Interval, date: &str, n: i64) -> Option<DateSpan> {
    let start = align(date, unit);
    Some(DateSpan::new(
        step(&start, unit, n),
        step(&start, unit, n + 1),
    ))
}

/// The start of the `unit` containing `date`: the day itself, the Monday on
/// or before it, the first of its month, quarter or year. A multi-unit
/// interval aligns to its single unit (`every 2 quarters` from 2026-02-10
/// starts on 2026-01-01, verified).
#[must_use]
pub fn align(date: &str, unit: Interval) -> String {
    let month = |date: &str| date[5..7].parse::<u32>().unwrap_or(1);
    match unit {
        Interval::Daily => date.to_string(),
        Interval::Weekly => {
            let weekday = weekday_of(date);
            add_days(date, 1 - weekday)
        }
        Interval::Monthly => format!("{}-01", &date[..7]),
        Interval::Quarterly => {
            let first = (month(date) - 1) / 3 * 3 + 1;
            format!("{}-{first:02}-01", &date[..4])
        }
        Interval::Yearly => format!("{}-01-01", &date[..4]),
    }
}

/// `start` moved by `k` units, counted from `start` itself so a month-end
/// start keeps its day where it can (2026-01-31, 02-28, 03-31: verified).
fn step(start: &str, unit: Interval, k: i64) -> String {
    match unit {
        Interval::Daily => add_days(start, k),
        Interval::Weekly => add_days(start, 7 * k),
        Interval::Monthly => add_months(start, k),
        Interval::Quarterly => add_months(start, 3 * k),
        Interval::Yearly => add_months(start, 12 * k),
    }
}
