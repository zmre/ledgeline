//! The report window of a Reporter command: `-b`, `-e`, `-p`, the interval
//! flags and `--today`, read the way hledger reads them, natively.
//!
//! - Flags apply in order, so the last `-b`/`-e` wins; `-p` sets both
//!   bounds and, with an interval word, the interval (as hledger's `-p`
//!   does). `-D/-W/-M/-Q/-Y` set the interval.
//! - `end` is **exclusive**, as hledger's `-e`: `-e 2026-12-01` reports
//!   through November 30. A command "as of the end" reads the last day in
//!   the window ([`Window::as_of`]); with no end, today.
//! - Dates are hledger's smart dates in the forms Reporter can read without
//!   a guess: `YYYY`, `YYYY-MM`, `YYYY-MM-DD` (`/` and `.` also separate),
//!   `YYYYqN`, `today`, `yesterday`, `tomorrow`, `this|last|next
//!   day|week|month|quarter|year`, and `N days|weeks|months|quarters|years
//!   ago|ahead`. A bound is its span's first day (`-e 2026-03` ends before
//!   March 1). Anything else is refused with the forms listed, rather than
//!   read differently from hledger.

use ledgeline_core::parse::date_query_bounds;
use ledgeline_core::reports::periods::{Interval, add_days, add_months, bucket_key, bucket_start};

use crate::spec::FlagUse;

/// A Reporter command's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// First day in it (`-b`), when bounded.
    pub from: Option<String>,
    /// First day after it (`-e`, exclusive), when bounded.
    pub to: Option<String>,
    /// The column grain, when one was asked for.
    pub interval: Option<Interval>,
    /// Today: `--today`, else the engine's clock.
    pub today: String,
}

impl Window {
    /// Read the flags of a command, `today` being the engine's clock.
    ///
    /// # Errors
    /// A message naming a date or period Reporter can't read.
    pub fn resolve(flags: &[FlagUse], today: &str) -> Result<Self, String> {
        let today = flags
            .iter()
            .rev()
            .find(|f| f.flag.long == "today")
            .and_then(|f| f.value.as_deref())
            .map_or_else(
                || Ok(today.to_string()),
                |value| span(value, today).map(|(start, _)| start),
            )?;
        let mut window = Self {
            from: None,
            to: None,
            interval: None,
            today,
        };
        for used in flags {
            let value = used.value.as_deref().unwrap_or_default();
            match used.flag.long {
                "begin" => window.from = Some(span(value, &window.today)?.0),
                "end" => window.to = Some(span(value, &window.today)?.0),
                "period" => {
                    let (interval, from, to) = period(value, &window.today)?;
                    window.from = from;
                    window.to = to;
                    if interval.is_some() {
                        window.interval = interval;
                    }
                }
                "daily" => window.interval = Some(Interval::Daily),
                "weekly" => window.interval = Some(Interval::Weekly),
                "monthly" => window.interval = Some(Interval::Monthly),
                "quarterly" => window.interval = Some(Interval::Quarterly),
                "yearly" => window.interval = Some(Interval::Yearly),
                _ => {}
            }
        }
        Ok(window)
    }

    /// The last day in the window: the day before `to`, else today.
    #[must_use]
    pub fn as_of(&self) -> String {
        self.to
            .as_deref()
            .map_or_else(|| self.today.clone(), |to| add_days(to, -1))
    }

    /// Whether `date` is in `[from, to)`.
    #[must_use]
    pub fn contains(&self, date: &str) -> bool {
        self.from.as_deref().is_none_or(|from| date >= from)
            && self.to.as_deref().is_none_or(|to| date < to)
    }
}

/// The forms a date may take, for messages.
const DATE_FORMS: &str = "YYYY, YYYY-MM, YYYY-MM-DD, YYYYqN, today, yesterday, tomorrow, \
                          this/last/next week|month|quarter|year, or N days|weeks|months|years \
                          ago|ahead";

fn refused(what: &str, value: &str) -> String {
    format!(
        "Reporter's own commands can't read the {what} `{}`; write it as {DATE_FORMS}",
        value.escape_debug()
    )
}

/// A smart date's span `[start, end)`.
fn span(value: &str, today: &str) -> Result<(String, String), String> {
    let lower = value.trim().to_ascii_lowercase();
    if let Some((Some(start), end)) = date_query_bounds(&lower)
        && !lower.contains("..")
        && !lower.contains(' ')
    {
        let end = end.unwrap_or_else(|| add_days(&start, 1));
        return Ok((start, end));
    }
    relative(&lower, today).ok_or_else(|| refused("date", value))
}

/// What `-p` sets: the interval, the start and the (exclusive) end.
type PeriodParts = (Option<Interval>, Option<String>, Option<String>);

/// `-p`: `[INTERVAL] [in] PERIOD`, where PERIOD is a smart date (its whole
/// span), `D1..D2`, `D1 to D2`, `from D`, `to D`, or a relative span.
fn period(value: &str, today: &str) -> Result<PeriodParts, String> {
    let lower = value.trim().to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let (interval, rest) = match words.split_first() {
        Some((first, rest)) => match interval_word(first) {
            Some(interval) => (Some(interval), rest),
            None => (None, &words[..]),
        },
        None => (None, &words[..]),
    };
    let rest = match rest.split_first() {
        Some((&"in", tail)) => tail,
        _ => rest,
    };
    let text = rest.join(" ");
    if text.is_empty() {
        return Ok((interval, None, None));
    }
    let bound = |word: &str| span(word, today).map(|(start, _)| start);
    let bounds = match rest {
        [from, "to" | ".." | "-", to] | ["from" | "since", from, "to" | ".." | "-", to] => {
            (Some(bound(from)?), Some(bound(to)?))
        }
        ["from" | "since", from] => (Some(bound(from)?), None),
        ["to" | "until", to] => (None, Some(bound(to)?)),
        [one] if one.contains("..") => {
            let (from, to) = one.split_once("..").unwrap_or((one, ""));
            (
                (!from.is_empty()).then(|| bound(from)).transpose()?,
                (!to.is_empty()).then(|| bound(to)).transpose()?,
            )
        }
        _ => {
            let (start, end) = span(&text, today).map_err(|_| refused("period", value))?;
            (Some(start), Some(end))
        }
    };
    Ok((interval, bounds.0, bounds.1))
}

fn interval_word(word: &str) -> Option<Interval> {
    match word {
        "daily" => Some(Interval::Daily),
        "weekly" => Some(Interval::Weekly),
        "monthly" => Some(Interval::Monthly),
        "quarterly" => Some(Interval::Quarterly),
        "yearly" | "annually" => Some(Interval::Yearly),
        _ => None,
    }
}

/// The span of a unit containing `date`, shifted by `n` units.
fn unit_span(unit: &str, date: &str, n: i64) -> Option<(String, String)> {
    let interval = match unit.trim_end_matches('s') {
        "day" => return Some((add_days(date, n), add_days(date, n + 1))),
        "week" => Interval::Weekly,
        "month" => Interval::Monthly,
        "quarter" => Interval::Quarterly,
        "year" => Interval::Yearly,
        _ => return None,
    };
    let start = bucket_start(&bucket_key(date, interval)).ok()?;
    let (start, end) = match interval {
        Interval::Weekly => (add_days(&start, 7 * n), add_days(&start, 7 * (n + 1))),
        Interval::Quarterly => (add_months(&start, 3 * n), add_months(&start, 3 * (n + 1))),
        Interval::Yearly => (add_months(&start, 12 * n), add_months(&start, 12 * (n + 1))),
        _ => (add_months(&start, n), add_months(&start, n + 1)),
    };
    Some((start, end))
}

/// The relative forms: `today`, `this month`, `3 weeks ago`, …
fn relative(text: &str, today: &str) -> Option<(String, String)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        ["today"] => unit_span("day", today, 0),
        ["yesterday"] => unit_span("day", today, -1),
        ["tomorrow"] => unit_span("day", today, 1),
        [which @ ("this" | "last" | "next"), unit] => {
            let n = match *which {
                "last" => -1,
                "next" => 1,
                _ => 0,
            };
            unit_span(unit, today, n)
        }
        [count, unit, direction @ ("ago" | "ahead")] => {
            let count: i64 = count.parse().ok().filter(|n| (0..=10_000).contains(n))?;
            let n = if *direction == "ago" { -count } else { count };
            // hledger: `3 weeks ago` is the day three weeks back.
            let day = match unit.trim_end_matches('s') {
                "day" => add_days(today, n),
                "week" => add_days(today, 7 * n),
                "month" => add_months(today, n),
                "quarter" => add_months(today, 3 * n),
                "year" => add_months(today, 12 * n),
                _ => return None,
            };
            unit_span("day", &day, 0)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::DataSpec;

    fn window(source: &str) -> Result<Window, String> {
        let words = shlex::split(source).expect("splits");
        let spec = DataSpec::from_words(&words).expect("valid");
        Window::resolve(spec.flags(), "2026-12-07")
    }

    fn bounds(source: &str) -> (Option<String>, Option<String>) {
        let w = window(source).expect("reads");
        (w.from, w.to)
    }

    fn some(a: &str, b: &str) -> (Option<String>, Option<String>) {
        (Some(a.into()), Some(b.into()))
    }

    #[test]
    fn absolute_dates_are_their_spans_first_day() {
        assert_eq!(
            bounds("trial-balance -b 2026 -e 2026-03"),
            some("2026-01-01", "2026-03-01")
        );
        assert_eq!(
            bounds("trial-balance -p 2026q2"),
            some("2026-04-01", "2026-07-01")
        );
        assert_eq!(
            bounds("trial-balance -p 2026-01..2026-04"),
            some("2026-01-01", "2026-04-01")
        );
        assert_eq!(
            bounds("trial-balance -p 'from 2026-02-03 to 2026-02-10'"),
            some("2026-02-03", "2026-02-10")
        );
    }

    #[test]
    fn relative_dates_follow_today() {
        assert_eq!(
            bounds("trial-balance -p 'last month'"),
            some("2026-11-01", "2026-12-01")
        );
        assert_eq!(
            bounds("trial-balance -b 'this year' -e today"),
            some("2026-01-01", "2026-12-07")
        );
        assert_eq!(
            bounds("trial-balance --today 2026-03-15 -p 'this quarter'"),
            some("2026-01-01", "2026-04-01")
        );
        assert_eq!(
            bounds("trial-balance -b '2 weeks ago'").0.as_deref(),
            Some("2026-11-23")
        );
    }

    #[test]
    fn intervals_come_from_flags_or_the_period() {
        let w = window("statement cashflow -p 'monthly in 2026'").expect("reads");
        assert_eq!(w.interval, Some(Interval::Monthly));
        assert_eq!(w.from.as_deref(), Some("2026-01-01"));
        assert_eq!(
            window("statement cashflow -Q").expect("reads").interval,
            Some(Interval::Quarterly)
        );
    }

    #[test]
    fn as_of_is_the_last_day_or_today() {
        assert_eq!(
            window("aging receivable -e 2026-12-01")
                .expect("reads")
                .as_of(),
            "2026-11-30"
        );
        assert_eq!(
            window("aging receivable").expect("reads").as_of(),
            "2026-12-07"
        );
    }

    #[test]
    fn unreadable_dates_are_refused_with_the_forms() {
        let error = window("aging receivable -e 'the ides of march'").expect_err("refused");
        assert!(error.contains("YYYY-MM-DD"), "{error}");
    }
}
