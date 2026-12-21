//! The report window of a Reporter command: `-b`, `-e`, `-p`, the interval
//! flags and `--today`, read the way hledger reads them, natively.
//!
//! The dates and period expressions are core's
//! ([`ledgeline_core::report_options::dates`]), the grammar hledger's report
//! flags use, and the flags combine as they do there:
//!
//! - `--today` applies wherever it is written; the last one wins.
//! - For each bound, the last flag that sets it wins: `-b` and `-e` set one
//!   each, and `-p` sets the bounds it names, keeping the other
//!   (`-e 2026-04 -p "from 2026-02"` keeps the end). An interval word in
//!   `-p` sets the interval, as `-D/-W/-M/-Q/-Y` do; the last one wins.
//! - `end` is **exclusive**, as hledger's `-e`: `-e 2026-12-01` reports
//!   through November 30. A command "as of the end" reads the last day in
//!   the window ([`Window::as_of`]); with no end, today.
//! - Reporter's commands group by one unit at a time, so a multi-unit
//!   interval (`biweekly`, `every 2 months`) is refused here.

use ledgeline_core::report_options::{OptionsError, dates};
use ledgeline_core::reports::periods::{Interval, add_days};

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
                |value| dates::smart_date_start(value, today).map_err(refused),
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
                "begin" => {
                    window.from =
                        Some(dates::smart_date_start(value, &window.today).map_err(refused)?);
                }
                "end" => {
                    window.to =
                        Some(dates::smart_date_start(value, &window.today).map_err(refused)?);
                }
                "period" => {
                    let parts = dates::period_expression(value, &window.today).map_err(refused)?;
                    if parts.begin.is_some() {
                        window.from = parts.begin;
                    }
                    if parts.end.is_some() {
                        window.to = parts.end;
                    }
                    match parts.interval {
                        None => {}
                        Some(dates::ReportInterval::Every { unit, every: 1 }) => {
                            window.interval = Some(unit);
                        }
                        Some(_) => {
                            return Err(format!(
                                "Reporter's own commands group by one day, week, month, quarter \
                                 or year at a time, not by the period `{}`",
                                value.escape_debug()
                            ));
                        }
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

fn refused(error: OptionsError) -> String {
    let reason = match error {
        OptionsError::Invalid(reason) => reason,
        OptionsError::Unsupported(reason) => reason,
    };
    format!("Reporter's own commands can't read {reason}")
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
    fn a_period_naming_one_bound_keeps_the_other() {
        // hledger 2.0.99: `-e 2026-04 -p "from 2026-02"` reports 2026-02..2026-04.
        assert_eq!(
            bounds("trial-balance -e 2026-04 -p 'from 2026-02'"),
            some("2026-02-01", "2026-04-01")
        );
        assert_eq!(
            bounds("trial-balance -b 2026-03 -p monthly"),
            (Some("2026-03-01".into()), None)
        );
    }

    #[test]
    fn multi_unit_intervals_are_refused() {
        let error = window("statement cashflow -p biweekly").expect_err("refused");
        assert!(error.contains("one day, week"), "{error}");
    }

    #[test]
    fn unreadable_dates_are_refused_with_the_forms() {
        let error = window("aging receivable -e 'the ides of march'").expect_err("refused");
        assert!(error.contains("YYYY-MM-DD"), "{error}");
    }
}
