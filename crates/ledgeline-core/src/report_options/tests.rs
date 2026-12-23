//! Every expectation here is hledger 2.0.99's answer to the same words
//! (2026-12-15), run with `--no-conf` on two small journals:
//!
//! - **F**: transactions from 2026-01-10 to 2026-05-20, a price on 04-30;
//! - **G**: transactions from 2026-02-10 to 2026-05-20, one posting dated
//!   2026-08-03, a secondary date of 2026-09-02, a price on 2026-09-15.
//!
//! Column dates were read from `-O json` (`prDates`, `cbrDates`), amounts
//! from the text output.

use super::dates::{period_expression, smart_date};
use super::*;
use crate::reports::periods::{Interval, add_days};

const TODAY: &str = "2026-12-07";

/// Flags or query terms, in a case table.
type Words = &'static [&'static str];
/// An expected bound, in a case table.
type Bound = Option<&'static str>;

/// A flag from its canonical form: `--long` or `--long=value`.
fn flag(word: &str) -> FlagUse {
    let long = word.strip_prefix("--").expect("a long flag");
    let (name, value) = match long.split_once('=') {
        Some((name, value)) => (name, Some(value.to_string())),
        None => (long, None),
    };
    FlagUse {
        flag: flags::by_long(name).unwrap_or_else(|| panic!("--{name} is in FLAGS")),
        value,
    }
}

fn opts(command: Command, flags: &[&str], query: &[&str]) -> Result<ReportOptions, OptionsError> {
    let flags: Vec<FlagUse> = flags.iter().map(|w| flag(w)).collect();
    interpret(command, &flags, query, TODAY)
}

fn bal(flags: &[&str], query: &[&str]) -> ReportOptions {
    opts(Command::Balance, flags, query).unwrap_or_else(|e| panic!("{flags:?} {query:?}: {e}"))
}

fn bounds(o: &ReportOptions) -> (Option<&str>, Option<&str>) {
    (o.begin.as_deref(), o.end.as_deref())
}

fn monthly() -> Option<ReportInterval> {
    Some(ReportInterval::one(Interval::Monthly))
}

fn quarterly() -> Option<ReportInterval> {
    Some(ReportInterval::one(Interval::Quarterly))
}

// ---------------------------------------------------------------------------
// Smart dates and period expressions
// ---------------------------------------------------------------------------

#[test]
fn smart_dates_read_as_hledger_reads_them() {
    // `bs -p DATE --today 2026-12-07 -O json`, cbrDates.
    let cases: &[(&str, &str, &str)] = &[
        ("today", "2026-12-07", "2026-12-08"),
        ("yesterday", "2026-12-06", "2026-12-07"),
        ("tomorrow", "2026-12-08", "2026-12-09"),
        ("thismonth", "2026-12-01", "2027-01-01"),
        ("this month", "2026-12-01", "2027-01-01"),
        ("lastyear", "2025-01-01", "2026-01-01"),
        ("next quarter", "2027-01-01", "2027-04-01"),
        ("this week", "2026-12-07", "2026-12-14"),
        ("last week", "2026-11-30", "2026-12-07"),
        ("this day", "2026-12-07", "2026-12-08"),
        ("2 months ago", "2026-10-01", "2026-11-01"),
        ("3 weeks ago", "2026-11-16", "2026-11-23"),
        ("2 days ahead", "2026-12-09", "2026-12-10"),
        ("in 2 months", "2027-02-01", "2027-03-01"),
        ("in 3 days", "2026-12-10", "2026-12-11"),
        ("1 year ago", "2025-01-01", "2026-01-01"),
        ("0 months ago", "2026-12-01", "2027-01-01"),
        ("q3", "2026-07-01", "2026-10-01"),
        ("Q1", "2026-01-01", "2026-04-01"),
        ("oct", "2026-10-01", "2026-11-01"),
        ("october", "2026-10-01", "2026-11-01"),
        ("10/1", "2026-10-01", "2026-10-02"),
        ("21", "2026-12-21", "2026-12-22"),
        ("12/25", "2026-12-25", "2026-12-26"),
        ("2026q2", "2026-04-01", "2026-07-01"),
        ("2026Q2", "2026-04-01", "2026-07-01"),
        ("202603", "2026-03-01", "2026-04-01"),
        ("20260315", "2026-03-15", "2026-03-16"),
        ("2026.3.5", "2026-03-05", "2026-03-06"),
        ("2026/3/5", "2026-03-05", "2026-03-06"),
        ("2026-3-5", "2026-03-05", "2026-03-06"),
    ];
    for (text, start, end) in cases {
        let span = smart_date(text, TODAY).unwrap_or_else(|e| panic!("`{text}`: {e}"));
        assert_eq!(
            (span.start.as_str(), span.end.as_str()),
            (*start, *end),
            "`{text}`"
        );
    }
}

/// `last`, `this` and `next` with a month or weekday name, on several
/// days: hledger 2.0.99's first and last day for each, from `print -b` and
/// `print -p` over a journal with an entry every day (`--today` as given).
#[test]
fn relative_month_and_weekday_names_read_as_hledger_reads_them() {
    let cases: &[(&str, &str, &str, &str)] = &[
        ("2025-12-15", "last tuesday", "2025-12-09", "2025-12-09"),
        ("2025-12-15", "next tuesday", "2025-12-16", "2025-12-16"),
        ("2025-12-15", "this tuesday", "2025-12-16", "2025-12-16"),
        ("2025-12-15", "lasttue", "2025-12-09", "2025-12-09"),
        ("2025-12-15", "next feb", "2026-02-01", "2026-02-28"),
        ("2025-12-15", "last february", "2025-02-01", "2025-02-28"),
        ("2025-12-15", "this february", "2026-02-01", "2026-02-28"),
        ("2025-12-15", "last december", "2024-12-01", "2024-12-31"),
        ("2025-12-15", "next december", "2026-12-01", "2026-12-31"),
        ("2025-12-15", "this mar", "2026-03-01", "2026-03-31"),
        ("2025-12-15", "nextmon", "2025-12-22", "2025-12-22"),
        ("2025-12-15", "last sun", "2025-12-14", "2025-12-14"),
        ("2026-02-12", "last tuesday", "2026-02-10", "2026-02-10"),
        ("2026-02-12", "next tuesday", "2026-02-17", "2026-02-17"),
        ("2026-02-12", "this tuesday", "2026-02-17", "2026-02-17"),
        ("2026-02-12", "lasttue", "2026-02-10", "2026-02-10"),
        ("2026-02-12", "next feb", "2027-02-01", "2027-02-28"),
        ("2026-02-12", "last february", "2025-02-01", "2025-02-28"),
        ("2026-02-12", "this february", "2027-02-01", "2027-02-28"),
        ("2026-02-12", "last december", "2025-12-01", "2025-12-31"),
        ("2026-02-12", "next december", "2026-12-01", "2026-12-31"),
        ("2026-02-12", "this mar", "2026-03-01", "2026-03-31"),
        ("2026-02-12", "nextmon", "2026-02-16", "2026-02-16"),
        ("2026-02-12", "last sun", "2026-02-08", "2026-02-08"),
        ("2026-02-10", "last tuesday", "2026-02-03", "2026-02-03"),
        ("2026-02-10", "next tuesday", "2026-02-17", "2026-02-17"),
        ("2026-02-10", "this tuesday", "2026-02-17", "2026-02-17"),
        ("2026-02-10", "lasttue", "2026-02-03", "2026-02-03"),
        ("2026-02-10", "next feb", "2027-02-01", "2027-02-28"),
        ("2026-02-10", "last february", "2025-02-01", "2025-02-28"),
        ("2026-02-10", "this february", "2027-02-01", "2027-02-28"),
        ("2026-02-10", "last december", "2025-12-01", "2025-12-31"),
        ("2026-02-10", "next december", "2026-12-01", "2026-12-31"),
        ("2026-02-10", "this mar", "2026-03-01", "2026-03-31"),
        ("2026-02-10", "nextmon", "2026-02-16", "2026-02-16"),
        ("2026-02-10", "last sun", "2026-02-08", "2026-02-08"),
        ("2026-03-01", "last tuesday", "2026-02-24", "2026-02-24"),
        ("2026-03-01", "next tuesday", "2026-03-03", "2026-03-03"),
        ("2026-03-01", "this tuesday", "2026-03-03", "2026-03-03"),
        ("2026-03-01", "lasttue", "2026-02-24", "2026-02-24"),
        ("2026-03-01", "next feb", "2027-02-01", "2027-02-28"),
        ("2026-03-01", "last february", "2026-02-01", "2026-02-28"),
        ("2026-03-01", "this february", "2027-02-01", "2027-02-28"),
        ("2026-03-01", "last december", "2025-12-01", "2025-12-31"),
        ("2026-03-01", "next december", "2026-12-01", "2026-12-31"),
        ("2026-03-01", "this mar", "2027-03-01", "2027-03-31"),
        ("2026-03-01", "nextmon", "2026-03-02", "2026-03-02"),
        ("2026-03-01", "last sun", "2026-02-22", "2026-02-22"),
        ("2026-01-31", "last tuesday", "2026-01-27", "2026-01-27"),
        ("2026-01-31", "next tuesday", "2026-02-03", "2026-02-03"),
        ("2026-01-31", "this tuesday", "2026-02-03", "2026-02-03"),
        ("2026-01-31", "lasttue", "2026-01-27", "2026-01-27"),
        ("2026-01-31", "next feb", "2026-02-01", "2026-02-28"),
        ("2026-01-31", "last february", "2025-02-01", "2025-02-28"),
        ("2026-01-31", "this february", "2026-02-01", "2026-02-28"),
        ("2026-01-31", "last december", "2025-12-01", "2025-12-31"),
        ("2026-01-31", "next december", "2026-12-01", "2026-12-31"),
        ("2026-01-31", "this mar", "2026-03-01", "2026-03-31"),
        ("2026-01-31", "nextmon", "2026-02-02", "2026-02-02"),
        ("2026-01-31", "last sun", "2026-01-25", "2026-01-25"),
    ];
    for (today, text, first, last) in cases {
        let span = smart_date(text, today).unwrap_or_else(|e| panic!("`{text}`: {e}"));
        assert_eq!(
            (span.start.as_str(), add_days(&span.end, -1).as_str()),
            (*first, *last),
            "`{text}` on {today}"
        );
    }
}

#[test]
fn period_expressions_set_the_bounds_they_name() {
    // `bs -p … --today 2026-12-07 -O json`; an open bound is the journal's
    // (F's 2026-01-10 and 2026-05-21) in hledger's answer, `None` here.
    let cases: &[(&str, Option<&str>, Option<&str>)] = &[
        ("2026-03..2026-05", Some("2026-03-01"), Some("2026-05-01")),
        ("2026-03 .. 2026-05", Some("2026-03-01"), Some("2026-05-01")),
        ("2026-03-2026-05", Some("2026-03-01"), Some("2026-05-01")),
        ("2026-03 to 2026-05", Some("2026-03-01"), Some("2026-05-01")),
        (
            "from 2026-03 to 2026-05",
            Some("2026-03-01"),
            Some("2026-05-01"),
        ),
        ("since 2026-03", Some("2026-03-01"), None),
        ("until 2026-05", None, Some("2026-05-01")),
        ("2026-03..thismonth", Some("2026-03-01"), Some("2026-12-01")),
        ("jan-apr", Some("2026-01-01"), Some("2026-04-01")),
        ("jan..apr", Some("2026-01-01"), Some("2026-04-01")),
        ("2026 to 2026-06", Some("2026-01-01"), Some("2026-06-01")),
        ("this year to 4/1", Some("2026-01-01"), Some("2026-04-01")),
        ("from 2026", Some("2026-01-01"), None),
        ("in 2026", Some("2026-01-01"), Some("2027-01-01")),
        ("in 2026-03", Some("2026-03-01"), Some("2026-04-01")),
        ("2026-02..", Some("2026-02-01"), None),
        ("2019-01-01-", Some("2019-01-01"), None),
    ];
    for (text, begin, end) in cases {
        let parts = period_expression(text, TODAY).unwrap_or_else(|e| panic!("`{text}`: {e}"));
        assert_eq!(
            (parts.begin.as_deref(), parts.end.as_deref()),
            (*begin, *end),
            "`{text}`"
        );
        assert_eq!(parts.interval, None, "`{text}`");
    }
}

#[test]
fn intervals_in_a_period_expression() {
    let every = |unit, every| Some(ReportInterval::Every { unit, every });
    let cases: &[(&str, Option<ReportInterval>, Option<&str>)] = &[
        ("monthly in 2026", monthly(), Some("2026-01-01")),
        ("monthly", monthly(), None),
        ("quarterly", quarterly(), None),
        ("every 2 weeks", every(Interval::Weekly, 2), None),
        ("biweekly", every(Interval::Weekly, 2), None),
        ("fortnightly", every(Interval::Weekly, 2), None),
        (
            "bimonthly in 2026",
            every(Interval::Monthly, 2),
            Some("2026-01-01"),
        ),
        (
            "every 2 months from 2026-02",
            every(Interval::Monthly, 2),
            Some("2026-02-01"),
        ),
        ("every 3 days", every(Interval::Daily, 3), None),
        ("every 2 quarters", every(Interval::Quarterly, 2), None),
        ("every year", every(Interval::Yearly, 1), None),
    ];
    for (text, interval, begin) in cases {
        let parts = period_expression(text, TODAY).unwrap_or_else(|e| panic!("`{text}`: {e}"));
        assert_eq!(parts.interval, *interval, "`{text}`");
        assert_eq!(parts.begin.as_deref(), *begin, "`{text}`");
    }
}

#[test]
fn dates_hledger_rejects_or_reads_by_rules_not_covered_are_refused() {
    for text in [
        // hledger rejects these.
        "mon",
        "from 2026-03 until 2026-05",
        "1/1 4/1",
        "in 2026..2027",
        "2026-13",
        "2026-02-30",
        // hledger reads a year of 10000 and 20261301; refused.
        "10000",
        "20261301",
        "the ides of march",
    ] {
        assert!(
            period_expression(text, TODAY).is_err(),
            "`{text}` is refused"
        );
    }
}

#[test]
fn intervals_on_a_custom_day_read_as_hledger_reads_them() {
    use ReportInterval::{DaysOfWeek, MonthAndDay, MonthDay, NthWeekdayOfMonth};
    let cases: &[(&str, ReportInterval, Option<&str>)] = &[
        ("every 15th day", MonthDay(15), None),
        (
            "every 15th day of month in 2026",
            MonthDay(15),
            Some("2026-01-01"),
        ),
        (
            "every 2nd monday",
            NthWeekdayOfMonth { nth: 2, weekday: 1 },
            None,
        ),
        (
            "every 3rd fri of month from 2026-02",
            NthWeekdayOfMonth { nth: 3, weekday: 5 },
            Some("2026-02-01"),
        ),
        ("every 11/05", MonthAndDay { month: 11, day: 5 }, None),
        ("every 29th nov", MonthAndDay { month: 11, day: 29 }, None),
        ("every nov 29th", MonthAndDay { month: 11, day: 29 }, None),
        ("every tue", DaysOfWeek(0b000_0010), None),
        ("every 2nd day of week", DaysOfWeek(0b000_0010), None),
        ("every fri,mon", DaysOfWeek(0b001_0001), None),
        ("every weekday", DaysOfWeek(0b001_1111), None),
        ("every weekendday", DaysOfWeek(0b110_0000), None),
    ];
    for (text, interval, begin) in cases {
        let parts = period_expression(text, TODAY).unwrap_or_else(|e| panic!("`{text}`: {e}"));
        assert_eq!(parts.interval, Some(*interval), "`{text}`");
        assert_eq!(parts.begin.as_deref(), *begin, "`{text}`");
    }
}

#[test]
fn intervals_on_a_custom_day_split_as_hledger_splits_them() {
    // `bal -p PERIOD -O json` (prDates) with hledger 2.0.99 on a journal
    // dated 2026-01-07 (a Wednesday) to 2026-03-31.
    let data = range("2026-01-07", "2026-03-31");
    let cases: &[(&str, &str)] = &[
        // Moves forward from an inferred start, past the journal's first date.
        (
            "every 15th day",
            "2026-01-15..2026-02-15 2026-02-15..2026-03-15 2026-03-15..2026-04-15",
        ),
        (
            "every 15th day to 2026-03-01",
            "2026-01-15..2026-02-15 2026-02-15..2026-03-15",
        ),
        // Forward past the end: nothing.
        ("every 15th day from 2026-01-20 to 2026-02-10", "empty"),
        (
            "every 15th day from 2026-01-10 to 2026-02-10",
            "2026-01-15..2026-02-15",
        ),
        // The 31st is the last day of a shorter month, and comes back.
        (
            "every 31st day",
            "2026-01-31..2026-02-28 2026-02-28..2026-03-31 2026-03-31..2026-04-30",
        ),
        (
            "every 30th day from 2026-01-31",
            "2026-02-28..2026-03-30 2026-03-30..2026-04-30",
        ),
        // Back when inferred, forward when given.
        (
            "every 2nd monday",
            "2025-12-08..2026-01-12 2026-01-12..2026-02-09 2026-02-09..2026-03-09 \
             2026-03-09..2026-04-13",
        ),
        (
            "every 2nd monday from 2026-01-07",
            "2026-01-12..2026-02-09 2026-02-09..2026-03-09 2026-03-09..2026-04-13",
        ),
        // A fifth Monday a month lacks falls in the next month, and the start
        // rule applies twice.
        (
            "every 5th monday",
            "2025-12-29..2026-02-02 2026-02-02..2026-03-02 2026-03-02..2026-03-30 \
             2026-03-30..2026-05-04",
        ),
        ("every 5th monday from 2026-01-01", "2026-03-02..2026-05-04"),
        // Once a year; a day past the month's end runs on.
        ("every 1/20", "2026-01-20..2027-01-20"),
        ("every 29th feb", "2026-03-01..2027-03-01"),
        // Weekdays move back, given a start or not.
        (
            "every tue from 2026-02-01 to 2026-02-20",
            "2026-01-27..2026-02-03 2026-02-03..2026-02-10 2026-02-10..2026-02-17 \
             2026-02-17..2026-02-24",
        ),
        (
            "every fri,mon to 2026-01-20",
            "2026-01-05..2026-01-09 2026-01-09..2026-01-12 2026-01-12..2026-01-16 \
             2026-01-16..2026-01-19 2026-01-19..2026-01-23",
        ),
        (
            "every weekendday to 2026-01-12",
            "2026-01-03..2026-01-04 2026-01-04..2026-01-10 2026-01-10..2026-01-11 \
             2026-01-11..2026-01-17",
        ),
    ];
    for (period, expected) in cases {
        let flag = format!("--period={period}");
        assert_eq!(
            columns(Command::Balance, &[flag.as_str()], &[], Some(&data)),
            *expected,
            "`{period}`"
        );
    }
}

// ---------------------------------------------------------------------------
// Precedence
// ---------------------------------------------------------------------------

#[test]
fn each_bound_comes_from_the_last_flag_that_sets_it() {
    // hledger's own test/cli/date-options.test, plus `bal -M … -O json` on G.
    let cases: &[(&[&str], Option<&str>, Option<&str>)] = &[
        (
            &["--begin=2019", "--begin=2019-02"],
            Some("2019-02-01"),
            None,
        ),
        (
            &["--end=2020", "--end=2019-02-01"],
            None,
            Some("2019-02-01"),
        ),
        (
            &["--begin=2019-01-01", "--period=2019-02"],
            Some("2019-02-01"),
            Some("2019-03-01"),
        ),
        (
            &["--period=2019", "--end=2019-01-20"],
            Some("2019-01-01"),
            Some("2019-01-20"),
        ),
        (
            &["--period=2026", "--begin=2026-03"],
            Some("2026-03-01"),
            Some("2027-01-01"),
        ),
        (
            &["--begin=2026-03", "--period=2026"],
            Some("2026-01-01"),
            Some("2027-01-01"),
        ),
        // A -p with no dates keeps both bounds.
        (
            &["--begin=2026-03", "--period=monthly"],
            Some("2026-03-01"),
            None,
        ),
        // A -p naming one bound keeps the other.
        (
            &["--end=2026-04", "--period=from 2026-02"],
            Some("2026-02-01"),
            Some("2026-04-01"),
        ),
        (
            &["--begin=2026-03", "--period=to 2026-05"],
            Some("2026-03-01"),
            Some("2026-05-01"),
        ),
        (
            &["--period=2026-02..2026-04", "--begin=2026-01"],
            Some("2026-01-01"),
            Some("2026-04-01"),
        ),
        (
            &["--period=2026-02..2026-04", "--end=2026-05"],
            Some("2026-02-01"),
            Some("2026-05-01"),
        ),
    ];
    for (flags, begin, end) in cases {
        assert_eq!(bounds(&bal(flags, &[])), (*begin, *end), "{flags:?}");
    }
}

#[test]
fn date_queries_intersect_with_the_flags_wherever_they_are() {
    let cases: &[(Words, Words, Bound, Bound)] = &[
        (
            &["--monthly", "--period=2026-03..2026-06"],
            &["date:2026-02..2026-05"],
            Some("2026-03-01"),
            Some("2026-05-01"),
        ),
        (
            &["--monthly", "--period=2026"],
            &["date:2026q2"],
            Some("2026-04-01"),
            Some("2026-07-01"),
        ),
        (
            &["--monthly", "--begin=2026-02-10"],
            &["date:2026-03.."],
            Some("2026-03-01"),
            None,
        ),
        (
            &[],
            &["date:2019", "date:2019-02"],
            Some("2019-02-01"),
            Some("2019-03-01"),
        ),
        (
            &[],
            &["date:2019-02", "date:2019-01-01-"],
            Some("2019-02-01"),
            Some("2019-03-01"),
        ),
    ];
    for (flags, query, begin, end) in cases {
        let o = bal(flags, query);
        assert_eq!(bounds(&o), (*begin, *end), "{flags:?} {query:?}");
        assert!(o.query.raw().is_empty(), "date: terms leave the query");
    }
}

#[test]
fn the_interval_is_the_last_one_set_and_a_date_query_beats_flags() {
    let cases: &[(&[&str], &[&str], Option<ReportInterval>)] = &[
        (
            &["--period=monthly in 2026", "--quarterly"],
            &[],
            quarterly(),
        ),
        (&["--quarterly", "--period=monthly in 2026"], &[], monthly()),
        // A -p with no interval keeps the earlier one.
        (&["--quarterly", "--period=2026"], &[], quarterly()),
        (&["--period=monthly", "--period=2026"], &[], monthly()),
        // hledger's test/cli/date-options.test: date: beats -Y, last wins.
        (
            &["--yearly"],
            &["date:monthly", "date:quarterly"],
            quarterly(),
        ),
        (&["--quarterly"], &["date:monthly"], monthly()),
        (&[], &["date:monthly in 2026q2"], monthly()),
    ];
    for (flags, query, interval) in cases {
        assert_eq!(bal(flags, query).interval, *interval, "{flags:?} {query:?}");
    }
}

#[test]
fn today_applies_wherever_it_is_written_and_the_last_wins() {
    let month = |flags: &[&str]| bounds(&bal(flags, &[])).0.map(str::to_string);
    let march = Some("2026-03-01".to_string());
    assert_eq!(month(&["--period=thismonth", "--today=2026-03-15"]), march);
    assert_eq!(month(&["--today=2026-03-15", "--period=thismonth"]), march);
    assert_eq!(
        month(&[
            "--today=2026-03-15",
            "--today=2026-05-02",
            "--period=thismonth"
        ]),
        Some("2026-05-01".to_string())
    );
    assert_eq!(month(&["--today=2026-03", "--period=thismonth"]), march);
    assert_eq!(month(&["--today=20260315", "--period=thismonth"]), march);
    // Relative to the caller's today (hledger's: the clock).
    assert_eq!(
        month(&["--today=last month", "--period=thismonth"]),
        Some("2026-11-01".to_string())
    );
    assert_eq!(bal(&["--today=2026-03-15"], &[]).today, "2026-03-15");
}

#[test]
fn accumulation_is_the_last_of_h_cumulative_change() {
    use Accumulation::{Change, Cumulative, Historical};
    // `bal -Q assets:bank …`: the title says which ("Balance changes",
    // "Ending balances (historical)", "(cumulative)").
    let cases: &[(&[&str], Accumulation)] = &[
        (&[], Change),
        (&["--historical", "--change"], Change),
        (&["--change", "--historical"], Historical),
        (&["--historical", "--cumulative"], Cumulative),
        (&["--cumulative", "--historical"], Historical),
        (&["--cumulative", "--change"], Change),
    ];
    for (flags, want) in cases {
        assert_eq!(bal(flags, &[]).accumulation, *want, "{flags:?}");
    }
    let bs = |flags: &[&str]| {
        opts(Command::BalanceSheet, flags, &[])
            .expect("reads")
            .accumulation
    };
    assert_eq!(bs(&[]), Historical);
    assert_eq!(bs(&["--change"]), Change);
    assert_eq!(
        opts(Command::BalanceSheetEquity, &[], &[])
            .expect("reads")
            .accumulation,
        Historical
    );
    assert_eq!(
        opts(Command::IncomeStatement, &[], &[])
            .expect("reads")
            .accumulation,
        Change
    );
}

#[test]
fn calculation_is_the_last_of_sum_budget_count_valuechange_gain() {
    use Calculation::{Budget, Count, Gain, Sum, ValueChange};
    // The report titles: "Budget performance", "Posting counts",
    // "Period-end value changes", "Incremental gain".
    let cases: &[(&[&str], Calculation)] = &[
        (&[], Sum),
        (&["--budget", "--sum"], Sum),
        (&["--sum", "--budget"], Budget(None)),
        (&["--count", "--sum"], Sum),
        (&["--sum", "--count"], Count),
        (&["--budget", "--count"], Count),
        (&["--valuechange", "--gain"], Gain),
        (&["--gain", "--valuechange"], ValueChange),
        (&["--budget=food"], Budget(Some("food".into()))),
        (&["--budget=food", "--budget"], Budget(None)),
    ];
    for (flags, want) in cases {
        assert_eq!(bal(flags, &[]).calculation, *want, "{flags:?}");
    }
}

#[test]
fn valuechange_and_gain_value_at_period_end_unless_told_otherwise() {
    use Accumulation::{Change, Historical};
    let at = |date: ValuationDate, commodity: Option<&str>| {
        Some(Valuation {
            date,
            commodity: commodity.map(str::to_string),
        })
    };
    let change = bal(&["--valuechange"], &[]);
    assert_eq!(change.valuation, at(ValuationDate::End, None));
    assert_eq!(change.accumulation, Change);
    assert_eq!(
        bal(&["--valuechange", "--exchange=€"], &[]).valuation,
        at(ValuationDate::End, Some("€"))
    );
    assert_eq!(
        bal(&["--gain"], &[]).valuation,
        at(ValuationDate::End, None)
    );
    assert_eq!(
        bal(&["--gain", "--value=then"], &[]).valuation,
        at(ValuationDate::Then, None)
    );
    // hledger 2.0.99: `bs --valuechange` shows changes ("Period-End Value
    // Changes"), unless -H keeps the balances.
    let bs = |flags: &[&str]| {
        opts(Command::BalanceSheet, flags, &[])
            .expect("reads")
            .accumulation
    };
    assert_eq!(bs(&["--valuechange"]), Change);
    assert_eq!(bs(&["--valuechange", "--historical"]), Historical);
    // hledger: "--valuechange only produces sensible results with
    // --value=end", "--gain cannot be combined with --cost".
    for refused in [
        &["--valuechange", "--value=now"][..],
        &["--value=then", "--valuechange"],
        &["--gain", "--cost"],
        &["--cost", "--gain"],
        &["--gain", "--value=transacted"],
    ] {
        assert!(
            matches!(
                opts(Command::Balance, refused, &[]),
                Err(OptionsError::Invalid(_))
            ),
            "{refused:?}"
        );
    }
}

#[test]
fn cost_and_valuation_are_separate_axes() {
    // `bal assets:broker` on F: 10 ACME bought @ 50 USD, priced 60 USD
    // later. Cost is 500 USD, end value 600 USD; cost-then-value is 500 USD.
    let end = |commodity: Option<&str>| {
        Some(Valuation {
            date: ValuationDate::End,
            commodity: commodity.map(str::to_string),
        })
    };
    let then = Some(Valuation {
        date: ValuationDate::Then,
        commodity: None,
    });
    let cases: &[(&[&str], Option<CostMode>, Option<Valuation>)] = &[
        // 500 both ways: -B sticks whichever comes first.
        (&["--market", "--cost"], Some(CostMode::Cost), end(None)),
        (&["--cost", "--market"], Some(CostMode::Cost), end(None)),
        (
            &["--exchange=USD", "--value=cost"],
            Some(CostMode::Cost),
            end(Some("USD")),
        ),
        (
            &["--value=cost", "--exchange=USD"],
            Some(CostMode::Cost),
            end(Some("USD")),
        ),
        // 500: a later --value=end doesn't undo cost.
        (
            &["--value=cost", "--value=end"],
            Some(CostMode::Cost),
            end(None),
        ),
        (
            &["--cost", "--value=then"],
            Some(CostMode::Cost),
            then.clone(),
        ),
        (
            &["--value=then", "--cost"],
            Some(CostMode::Cost),
            then.clone(),
        ),
        // 600: the last valuation flag wins.
        (&["--value=then", "--market"], None, end(None)),
        (&["--exchange=EUR", "--market"], None, end(None)),
        (&["--market", "--exchange=EUR"], None, end(Some("EUR"))),
        // 10 ACME (no price on the posting date).
        (&["--exchange=USD", "--value=then"], None, then.clone()),
        (&["--value=transacted"], Some(CostMode::Transacted), None),
    ];
    for (flags, cost, valuation) in cases {
        let o = bal(flags, &[]);
        assert_eq!((&o.cost, &o.valuation), (cost, valuation), "{flags:?}");
    }
}

#[test]
fn value_takes_hledgers_words_abbreviations_and_exact_dates() {
    let valuation = |value: &str| {
        bal(&[&format!("--value={value}")], &[])
            .valuation
            .map(|v| (v.date, v.commodity))
    };
    use ValuationDate::{At, End, Now, Then};
    assert_eq!(valuation("t"), Some((Then, None)));
    assert_eq!(valuation("e"), Some((End, None)));
    assert_eq!(valuation("n"), Some((Now, None)));
    assert_eq!(valuation("now"), Some((Now, None)));
    assert_eq!(valuation("end,EUR"), Some((End, Some("EUR".into()))));
    assert_eq!(valuation("end,\"USD\""), Some((End, Some("USD".into()))));
    // An empty commodity is the no-symbol one (hledger warns of `""`).
    assert_eq!(valuation("then,"), Some((Then, Some(String::new()))));
    assert_eq!(valuation("then,\"\""), Some((Then, Some(String::new()))));
    for date in ["2026-05-01", "2026/05/01", "2026.05.01", "20260501"] {
        assert_eq!(
            valuation(date),
            Some((At("2026-05-01".into()), None)),
            "{date}"
        );
    }
    assert_eq!(bal(&["--value=c"], &[]).cost, Some(CostMode::Cost));
    // hledger: "could not parse … as valuation type".
    for bad in ["END", "th", "bogus", "2026-04", "2026-5-1"] {
        assert!(
            matches!(
                opts(Command::Balance, &[&format!("--value={bad}")], &[]),
                Err(OptionsError::Invalid(_))
            ),
            "--value={bad}"
        );
    }
}

#[test]
fn cost_with_a_commodity_values_at_period_end_and_the_last_cost_flag_wins() {
    // Checked on hledger 2.0.99, 2026-12-20: `--value=cost,€` reports as
    // `-B -X €`; of `-B` and `--value=transacted`, the later one counts.
    let both = |flags: &[&str]| {
        let o = bal(flags, &[]);
        (o.cost, o.valuation.map(|v| (v.date, v.commodity)))
    };
    let in_usd = Some((ValuationDate::End, Some("USD".to_string())));
    assert_eq!(
        both(&["--value=cost,USD"]),
        (Some(CostMode::Cost), in_usd.clone())
    );
    assert_eq!(
        both(&["--value=transacted,USD"]),
        (Some(CostMode::Transacted), in_usd)
    );
    assert_eq!(
        both(&["--market", "--value=cost"]),
        (Some(CostMode::Cost), Some((ValuationDate::End, None)))
    );
    assert_eq!(
        both(&["--cost", "--value=transacted"]),
        (Some(CostMode::Transacted), None)
    );
    assert_eq!(
        both(&["--value=transacted", "--cost"]),
        (Some(CostMode::Cost), None)
    );
}

#[test]
fn depth_combines_as_hledger_combines_it() {
    // hledger's test/balance/depth.test, plus `bal -N …` on F.
    let flat = |flags: &[&str], query: &[&str]| bal(flags, query).depth.flat;
    assert_eq!(flat(&["--depth=2", "--depth=1"], &[]), Some(1));
    assert_eq!(flat(&["--depth=1", "--depth=2"], &[]), Some(2));
    assert_eq!(flat(&[], &["depth:1", "depth:2"]), Some(1));
    assert_eq!(flat(&[], &["depth:2", "depth:1"]), Some(1));
    assert_eq!(flat(&["--depth=2"], &["depth:1"]), Some(1));
    assert_eq!(flat(&["--depth=2"], &["depth:3"]), Some(2));
    assert_eq!(flat(&["--depth=0"], &[]), Some(0));
    assert!(bal(&["--depth=2"], &["depth:1"]).query.raw().is_empty());

    let depth =
        |flags: &[&str], query: &[&str], account: &str| bal(flags, query).depth.depth_for(account);
    let both = ["--depth=assets=1", "--depth=2"];
    assert_eq!(depth(&both, &[], "assets:bank"), Some(1));
    assert_eq!(depth(&both, &[], "expenses:food:dining"), Some(2));
    let specific = ["--depth=assets:bank=2", "--depth=assets=1"];
    assert_eq!(depth(&specific, &[], "assets:bank"), Some(2));
    assert_eq!(depth(&specific, &[], "assets:cash"), Some(1));
    assert_eq!(
        depth(&["--depth=assets=2", "--depth=1"], &[], "income:gifts"),
        Some(1)
    );
    // The deepest first match wins; equal ones, the later.
    let deeper = ["--depth=food=2", "--depth=expenses=3"];
    assert_eq!(depth(&deeper, &[], "expenses:food:dining"), Some(2));
    assert_eq!(depth(&deeper, &[], "expenses:rent"), Some(3));
    let cases: &[(&[&str], Option<usize>)] = &[
        (&["--depth=exp=1", "--depth=expenses=3"], Some(3)),
        (&["--depth=expenses=3", "--depth=exp=1"], Some(1)),
        (&["--depth=expenses=3", "--depth=expenses=1"], Some(1)),
    ];
    for (flags, want) in cases {
        assert_eq!(depth(flags, &[], "expenses:rent"), *want, "{flags:?}");
    }
    let dining: &[(&[&str], Option<usize>)] = &[
        (&["--depth=dining=1", "--depth=food:din=2"], Some(2)),
        (&["--depth=food:dining=1", "--depth=dining=2"], Some(2)),
        (&["--depth=ing$=1", "--depth=food=2"], Some(1)),
        (&["--depth=d:din=2"], Some(2)),
        (&["--depth=EXPENSES=1"], Some(1)),
    ];
    for (flags, want) in dining {
        assert_eq!(
            depth(flags, &[], "expenses:food:dining"),
            *want,
            "{flags:?}"
        );
    }
    // aregister ignores every depth: `areg checking depth:1`, `--depth 1`
    // and `--depth assets=1` all list `income:salary:x` in full.
    for (flags, query) in [
        (&[][..], &["checking", "depth:1"][..]),
        (&["--depth=1"][..], &["checking"][..]),
        (
            &["--depth=assets=1", "--depth=0"][..],
            &["checking", "depth:food=1"][..],
        ),
    ] {
        let areg = opts(Command::Aregister, flags, query).expect("reads");
        assert!(areg.depth.is_unlimited(), "{flags:?} {query:?}");
    }
    // Query rules read the same.
    assert_eq!(
        depth(&[], &["depth:food=2", "depth:expenses=1"], "expenses:rent"),
        Some(1)
    );
    assert_eq!(
        depth(&["--depth=2"], &["depth:assets=1"], "assets:bank"),
        Some(1)
    );
    // `--depth 0 --depth expenses=1`: expenses at 1, every other account at
    // 0 (folded into the total, no row).
    let zero_and_rule = |account| depth(&["--depth=0", "--depth=expenses=1"], &[], account);
    assert_eq!(zero_and_rule("expenses:food"), Some(1));
    assert_eq!(zero_and_rule("assets:bank"), Some(0));
    // Flag and query rules together, the query's after the flags': of two
    // equally specific rules the query's wins (hledger 2.0.99,
    // `bal --depth expenses=2 depth:expenses=1` shows `expenses`).
    let both = |flags: &[&str], query: &[&str], account| depth(flags, query, account);
    assert_eq!(
        both(
            &["--depth=assets=1"],
            &["depth:food=2"],
            "expenses:food:dining"
        ),
        Some(2)
    );
    assert_eq!(
        both(&["--depth=assets=1"], &["depth:food=2"], "assets:bank"),
        Some(1)
    );
    assert_eq!(
        both(
            &["--depth=expenses=2"],
            &["depth:expenses=1"],
            "expenses:food"
        ),
        Some(1)
    );
    assert_eq!(
        both(
            &["--depth=expenses=1"],
            &["depth:expenses=2"],
            "expenses:food"
        ),
        Some(2)
    );
    // A negated depth limits nothing.
    assert_eq!(both(&[], &["not:depth:1"], "expenses:food:dining"), None);
}

#[test]
fn repeated_flags_last_wins_or_accumulate() {
    // `--tree --flat` is flat, `--flat --tree` a tree (bs and bal).
    assert_eq!(bal(&["--tree", "--flat"], &[]).layout, Layout::Flat);
    assert_eq!(bal(&["--flat", "--tree"], &[]).layout, Layout::Tree);
    assert_eq!(
        opts(Command::BalanceSheet, &[], &[]).expect("reads").layout,
        Layout::Flat
    );
    // `--pivot payee --pivot code`: rows named by code.
    assert_eq!(
        bal(&["--pivot=payee", "--pivot=code"], &[]).pivot,
        Some(vec![PivotField::Code])
    );
    assert_eq!(
        bal(&["--pivot=desc:client"], &[]).pivot,
        Some(vec![
            PivotField::Description,
            PivotField::Tag("client".into())
        ])
    );
    // `--drop 1 --drop 2` drops two.
    assert_eq!(bal(&["--drop=1", "--drop=2"], &[]).drop, 2);
    assert_eq!(
        bal(&["--alias=a=b", "--alias=/x/=y"], &[]).aliases,
        ["a=b", "/x/=y"]
    );
    // `reg -C -P`: cleared or pending; `-U -C`: unmarked or cleared.
    assert_eq!(
        bal(&["--cleared", "--pending"], &[]).statuses,
        [Status::Cleared, Status::Pending]
    );
    assert_eq!(
        bal(&["--forecast=2026", "--forecast"], &[]).forecast,
        Some(Forecast {
            begin: None,
            end: None,
            explicit: false
        })
    );
    assert_eq!(
        bal(&["--forecast=2026-01..2026-06"], &[]).forecast,
        Some(Forecast {
            begin: Some("2026-01-01".into()),
            end: Some("2026-06-01".into()),
            explicit: true
        })
    );
}

/// `date2:` terms narrow the requested span for `register` always and for
/// the others only with `--date2` (hledger 2.0.99's `reportSpan`, checked
/// 2026-12-21); each kind of term is also kept apart, and a negated
/// `date2:` stays in the query.
#[test]
fn date2_terms_narrow_the_span_for_register_or_with_date2() {
    let query = [
        "date:2026-01..2026-06",
        "date2:2026-02..2026-04",
        "not:date2:2026-03",
    ];
    let bounded = |begin: &str, end: &str| Bounds {
        begin: Some(begin.to_string()),
        end: Some(end.to_string()),
    };
    let balance = bal(&["--begin=2026-01-15"], &query);
    assert_eq!(bounds(&balance), (Some("2026-01-15"), Some("2026-06-01")));
    assert_eq!(
        balance.dates,
        DateTerms {
            period: Some(Bounds {
                begin: Some("2026-01-15".to_string()),
                end: None,
            }),
            date: Some(bounded("2026-01-01", "2026-06-01")),
            date2: vec![bounded("2026-02-01", "2026-04-01")],
        }
    );
    assert!(
        balance
            .query
            .raw()
            .contains("not:date2:from 2026-03-01 to 2026-04-01"),
        "{}",
        balance.query.raw()
    );
    let narrowed = (Some("2026-02-01"), Some("2026-04-01"));
    assert_eq!(bounds(&bal(&["--date2"], &query)), narrowed);
    let register = opts(Command::Register, &[], &query).expect("reads");
    assert_eq!(bounds(&register), narrowed);
}

#[test]
fn query_terms_become_a_core_query_and_aregister_takes_its_account() {
    let o = bal(
        &[],
        &["expenses", "not:desc:transfer", "type:RX", "date2:2026-02"],
    );
    assert_eq!(o.query.unsupported(), None);
    assert!(!o.query.raw().contains("date2"), "{}", o.query.raw());
    let areg = opts(Command::Aregister, &[], &["assets:checking", "desc:x"]).expect("reads");
    assert_eq!(areg.account.as_deref(), Some("assets:checking"));
    assert_eq!(areg.query.raw(), "desc:x");
    for (term, refused) in [
        ("expr:'a and b'", false),
        ("any:cash", false),
        ("change:>100", false),
        ("::amazon", false),
        ("find:amazon", false),
        ("inacct:cash", true),
        ("expr:cash or change:>100", true),
        ("not:date:2026", false),
    ] {
        let result = opts(Command::Balance, &[], &[term]);
        assert_eq!(result.is_err(), refused, "{term}: {result:?}");
    }
}

// ---------------------------------------------------------------------------
// The report span
// ---------------------------------------------------------------------------

fn range(first: &str, last: &str) -> DataRange {
    DataRange {
        first: first.into(),
        last: last.into(),
    }
}

/// Journal F's dates, and G's.
fn f() -> DataRange {
    range("2026-01-10", "2026-05-20")
}

fn g() -> DataRange {
    range("2026-02-10", "2026-08-03")
}

fn columns(command: Command, flags: &[&str], query: &[&str], data: Option<&DataRange>) -> String {
    let o = opts(command, flags, query).unwrap_or_else(|e| panic!("{flags:?}: {e}"));
    let dates = JournalDates {
        range: data.cloned(),
        last_price: None,
    };
    match o.span(&dates).expect("a span") {
        ReportSpan::Empty => "empty".to_string(),
        ReportSpan::Columns(columns) => columns
            .iter()
            .map(|c| format!("{}..{}", c.start, c.end))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

#[test]
fn the_report_span_follows_hledger() {
    use Command::{Balance, BalanceSheet};
    let cases: &[(Command, Words, Words, Option<DataRange>, &str)] = &[
        // Inferred starts align to the unit; the end widens to whole units.
        (
            Balance,
            &["--monthly"],
            &[],
            Some(f()),
            "2026-01-01..2026-02-01 2026-02-01..2026-03-01 2026-03-01..2026-04-01 \
             2026-04-01..2026-05-01 2026-05-01..2026-06-01",
        ),
        // The query doesn't trim the span to what it matches.
        (
            Balance,
            &["--quarterly"],
            &["rent"],
            Some(f()),
            "2026-01-01..2026-04-01 2026-04-01..2026-07-01",
        ),
        // An explicit start is kept as it is.
        (
            Balance,
            &["--monthly", "--begin=2026-02-10"],
            &[],
            Some(f()),
            "2026-02-10..2026-03-10 2026-03-10..2026-04-10 2026-04-10..2026-05-10 \
             2026-05-10..2026-06-10",
        ),
        (
            Balance,
            &["--monthly", "--end=2026-03-10"],
            &[],
            Some(f()),
            "2026-01-01..2026-02-01 2026-02-01..2026-03-01 2026-03-01..2026-04-01",
        ),
        (
            Balance,
            &["--monthly", "--begin=2026-02-10", "--end=2026-03-10"],
            &[],
            Some(f()),
            "2026-02-10..2026-03-10",
        ),
        (
            Balance,
            &["--weekly", "--end=2026-01-20"],
            &[],
            Some(f()),
            "2026-01-05..2026-01-12 2026-01-12..2026-01-19 2026-01-19..2026-01-26",
        ),
        (
            Balance,
            &["--period=every 2 weeks", "--end=2026-02-01"],
            &[],
            Some(f()),
            "2026-01-05..2026-01-19 2026-01-19..2026-02-02",
        ),
        (
            Balance,
            &["--yearly", "--begin=2026-02-10"],
            &[],
            Some(f()),
            "2026-02-10..2027-02-10",
        ),
        (
            Balance,
            &["--daily", "--period=2026-01-09..2026-01-12"],
            &[],
            Some(f()),
            "2026-01-09..2026-01-10 2026-01-10..2026-01-11 2026-01-11..2026-01-12",
        ),
        // Outside the journal: still one column.
        (
            Balance,
            &["--monthly", "--end=2026-01-01"],
            &[],
            Some(f()),
            "2026-01-01..2026-02-01",
        ),
        (
            Balance,
            &["--monthly", "--begin=2026-07-01"],
            &[],
            Some(f()),
            "2026-07-01..2026-08-01",
        ),
        (
            BalanceSheet,
            &["--monthly", "--end=2026-01-01"],
            &[],
            Some(g()),
            "2026-01-01..2026-02-01",
        ),
        (
            BalanceSheet,
            &["--quarterly", "--end=2026-01-01"],
            &[],
            Some(g()),
            "2026-01-01..2026-04-01",
        ),
        (
            Balance,
            &["--monthly", "--end=2026-02-01"],
            &[],
            Some(g()),
            "2026-02-01..2026-03-01",
        ),
        // A posting date (2026-08-03) extends G's span.
        (
            Balance,
            &["--quarterly"],
            &[],
            Some(g()),
            "2026-01-01..2026-04-01 2026-04-01..2026-07-01 2026-07-01..2026-10-01",
        ),
        (
            Balance,
            &["--period=bimonthly"],
            &[],
            Some(g()),
            "2026-02-01..2026-04-01 2026-04-01..2026-06-01 2026-06-01..2026-08-01 \
             2026-08-01..2026-10-01",
        ),
        (
            Balance,
            &["--period=every 2 quarters"],
            &[],
            Some(g()),
            "2026-01-01..2026-07-01 2026-07-01..2027-01-01",
        ),
        (
            Balance,
            &["--period=every 3 days", "--end=2026-02-20"],
            &[],
            Some(g()),
            "2026-02-10..2026-02-13 2026-02-13..2026-02-16 2026-02-16..2026-02-19 \
             2026-02-19..2026-02-22",
        ),
        (
            Balance,
            &["--monthly", "--begin=2026-03-15", "--end=2026-03-20"],
            &[],
            Some(g()),
            "2026-03-15..2026-04-15",
        ),
        (
            Balance,
            &["--quarterly", "--begin=2026-03-15"],
            &[],
            Some(g()),
            "2026-03-15..2026-06-15 2026-06-15..2026-09-15",
        ),
        (
            Balance,
            &["--quarterly", "--end=2026-03-15"],
            &[],
            Some(g()),
            "2026-01-01..2026-04-01",
        ),
        (
            Balance,
            &["--weekly", "--period=2026-03"],
            &[],
            Some(g()),
            "2026-03-01..2026-03-08 2026-03-08..2026-03-15 2026-03-15..2026-03-22 \
             2026-03-22..2026-03-29 2026-03-29..2026-04-05",
        ),
        // Month ends keep their day where they can.
        (
            Balance,
            &["--monthly", "--begin=2026-01-31", "--end=2026-05-01"],
            &[],
            Some(f()),
            "2026-01-31..2026-02-28 2026-02-28..2026-03-31 2026-03-31..2026-04-30 \
             2026-04-30..2026-05-31",
        ),
        (
            Balance,
            &["--yearly", "--begin=2024-02-29", "--end=2027-01-01"],
            &[],
            Some(f()),
            "2024-02-29..2025-02-28 2025-02-28..2026-02-28 2026-02-28..2027-02-28",
        ),
        // No interval: one column, or empty.
        (BalanceSheet, &[], &[], Some(g()), "2026-02-10..2026-08-04"),
        (
            BalanceSheet,
            &["--end=2026-03-15"],
            &[],
            Some(g()),
            "2026-02-10..2026-03-15",
        ),
        (
            BalanceSheet,
            &["--begin=2026-03-15"],
            &[],
            Some(g()),
            "2026-03-15..2026-08-04",
        ),
        (
            BalanceSheet,
            &["--begin=2026-03-01", "--end=2026-03-02"],
            &[],
            Some(g()),
            "2026-03-01..2026-03-02",
        ),
        (
            BalanceSheet,
            &["--begin=2026-10-01"],
            &[],
            Some(g()),
            "empty",
        ),
        (BalanceSheet, &["--end=2026-01-01"], &[], Some(g()), "empty"),
        (
            BalanceSheet,
            &[],
            &["date:2026-03"],
            Some(g()),
            "2026-03-01..2026-04-01",
        ),
        // A requested period with no day in it is empty, interval or not.
        (
            Balance,
            &["--monthly", "--begin=2026-03-01", "--end=2026-03-01"],
            &[],
            Some(g()),
            "empty",
        ),
        (
            Balance,
            &["--monthly", "--begin=2026-03-10", "--end=2026-03-01"],
            &[],
            Some(g()),
            "empty",
        ),
        (
            BalanceSheet,
            &["--monthly", "--begin=2026-04"],
            &["date:2026-03"],
            Some(g()),
            "empty",
        ),
        (
            BalanceSheet,
            &[],
            &["date:2026-03", "date:2026-05"],
            Some(g()),
            "empty",
        ),
        // No journal dates.
        (BalanceSheet, &[], &[], None, "empty"),
        (BalanceSheet, &["--monthly"], &[], None, "empty"),
        (
            BalanceSheet,
            &["--monthly", "--begin=2026-03"],
            &[],
            None,
            "2026-03-01..2026-04-01",
        ),
        (
            BalanceSheet,
            &["--monthly", "--end=2026-03"],
            &[],
            None,
            "2026-03-01..2026-04-01",
        ),
        (
            BalanceSheet,
            &["--monthly", "--period=2026q1"],
            &[],
            None,
            "2026-01-01..2026-02-01 2026-02-01..2026-03-01 2026-03-01..2026-04-01",
        ),
    ];
    for (command, flags, query, data, want) in cases {
        assert_eq!(
            columns(*command, flags, query, data.as_ref()),
            *want,
            "{} {flags:?} {query:?} over {data:?}",
            command.name()
        );
    }
}

#[test]
fn the_data_range_counts_posting_dates_not_prices_and_date2_on_request() {
    let journal = crate::parse_journal(
        "2026-02-10 a\n    assets:bank  100 USD\n    income:pay\n\n\
         2026-04-05 b\n    expenses:misc  10 USD  ; date:2026-08-03\n    assets:bank\n\n\
         2026-05-20=2026-09-02 c\n    expenses:misc  5 USD\n    assets:bank\n\n\
         P 2026-09-15 EUR 1.1 USD\n",
        "g.journal",
    )
    .expect("parses");
    assert_eq!(DataRange::of_journal(&journal, false), Some(g()));
    // `bal -M --date2` on G runs to 2026-09-01..2026-10-01.
    assert_eq!(
        DataRange::of_journal(&journal, true),
        Some(range("2026-02-10", "2026-09-02"))
    );
    let empty = crate::parse_journal("account assets:x\n", "e.journal").expect("parses");
    assert_eq!(DataRange::of_journal(&empty, false), None);
    // The P date is kept apart, for reports valued at period end; a price
    // dated after today doesn't count.
    let dates = JournalDates::of_journal(&journal, false, "2026-12-20");
    assert_eq!(dates.last_price.as_deref(), Some("2026-09-15"));
    assert_eq!(dates.range, Some(g()));
    let dates = JournalDates::of_journal(&journal, false, "2026-09-14");
    assert_eq!(dates.last_price, None);
}

/// The columns of `bal FLAGS` over `journal`, its dates read as a report
/// reads them.
fn columns_over(journal: &str, flags: &[&str]) -> String {
    let journal = crate::parse_journal(journal, "v.journal").expect("parses");
    let o = bal(flags, &[]);
    let dates = JournalDates::of_journal(&journal, o.date2, &o.today);
    match o.span(&dates).expect("a span") {
        ReportSpan::Empty => "empty".to_string(),
        ReportSpan::Columns(columns) => columns
            .iter()
            .map(|c| format!("{}..{}", c.start, c.end))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Observed with hledger 2.0.99 (`bal … -O json`, `prDates`).
#[test]
fn prices_extend_the_end_only_when_valued_at_period_end() {
    let v = "P 2000-01-01 A 1 B\nP 2000-04-15 A 4 B\n\n\
             2000-01-01\n    (a)  1 A\n\n2000-02-10\n    (a)  1 A\n";
    let to_march = "2000-01-01..2000-02-01 2000-02-01..2000-03-01";
    let to_may = "2000-01-01..2000-02-01 2000-02-01..2000-03-01 \
                  2000-03-01..2000-04-01 2000-04-01..2000-05-01";
    let cases: &[(Words, &str)] = &[
        (&["--monthly"], to_march),
        // Valued at period end, in every spelling, with cost too: the day
        // after the latest P directive is the inferred end.
        (&["--monthly", "--value=end"], to_may),
        (&["--monthly", "--market"], to_may),
        (&["--monthly", "--exchange=B"], to_may),
        (&["--monthly", "--value=end,B"], to_may),
        (&["--monthly", "--cost", "--market"], to_may),
        (&["--monthly", "--value=then", "--market"], to_may),
        (&["--monthly", "--historical", "--market"], to_may),
        // Any other valuation, or cost alone: prices don't count.
        (&["--monthly", "--market", "--value=then"], to_march),
        (&["--monthly", "--value=now"], to_march),
        (&["--monthly", "--value=2000-06-01"], to_march),
        (&["--monthly", "--value=cost"], to_march),
        (&["--monthly", "--cost"], to_march),
        // Explicit bounds win; the start is never taken from prices.
        (&["--monthly", "--market", "--end=2000-03-01"], to_march),
        (
            &["--monthly", "--market", "--begin=2000-02-01"],
            "2000-02-01..2000-03-01 2000-03-01..2000-04-01 2000-04-01..2000-05-01",
        ),
        (
            &["--quarterly", "--market"],
            "2000-01-01..2000-04-01 2000-04-01..2000-07-01",
        ),
        // With no interval too.
        (&["--market"], "2000-01-01..2000-04-16"),
        (&[], "2000-01-01..2000-02-11"),
    ];
    for (flags, want) in cases {
        assert_eq!(columns_over(v, flags), *want, "{flags:?}");
    }
    // Daily: the last column is the latest price's day.
    let daily = columns_over(v, &["--daily", "--market"]);
    assert!(daily.ends_with(" 2000-04-15..2000-04-16"), "{daily}");
    // Prices before the journal don't move its start.
    let early = "P 1999-10-01 A 1 B\nP 2000-04-15 A 4 B\n\n2000-01-01\n    (a)  1 A\n";
    assert_eq!(columns_over(early, &["--monthly", "--market"]), to_may);
    // Prices inferred from costs never count.
    let costs = "2000-01-01\n    (a)  1 A @ 2 B\n\n2000-02-10\n    (a)  1 A @ 3 B\n";
    assert_eq!(columns_over(costs, &["--monthly", "--market"]), to_march);
    // Prices only: the end stands in for the journal's first day.
    let prices = "P 2000-04-30 A 4 B\n";
    let cases: &[(Words, &str)] = &[
        (&["--monthly", "--market"], "2000-05-01..2000-06-01"),
        (&["--quarterly", "--market"], "2000-04-01..2000-07-01"),
        (&["--yearly", "--market"], "2000-01-01..2001-01-01"),
        (
            &["--monthly", "--market", "--end=2000-03-01"],
            "2000-03-01..2000-04-01",
        ),
        (&["--monthly"], "empty"),
    ];
    for (flags, want) in cases {
        assert_eq!(columns_over(prices, flags), *want, "{flags:?}");
    }
}

#[test]
fn too_many_columns_are_refused() {
    let o = bal(&["--daily", "--period=2000..2026"], &[]);
    assert!(matches!(
        o.span(&JournalDates::default()),
        Err(OptionsError::Unsupported(_))
    ));
}

/// The allowlist and the meaning stay together: every flag an hledger report
/// may use is interpreted, and only Reporter's own flags are not.
#[test]
fn every_allowed_hledger_flag_has_a_meaning() {
    for def in flags::FLAGS {
        let value = match def.arity {
            flags::Arity::None | flags::Arity::Optional => None,
            flags::Arity::Required => Some(
                match def.long {
                    "depth" | "drop" => "1",
                    "value" => "end",
                    "exchange" => "USD",
                    "period" | "begin" | "end" | "today" => "2026",
                    "pivot" => "payee",
                    "alias" => "a=b",
                    "by" => "customer",
                    "buckets" => "30",
                    other => panic!("no sample value for --{other}"),
                }
                .to_string(),
            ),
        };
        let used = FlagUse { flag: def, value };
        let result = interpret::<&str>(Command::Balance, &[used], &[], TODAY);
        let hledgers = def.applies.contains(flags::Commands::HLEDGER);
        assert_eq!(result.is_ok(), hledgers, "--{}: {result:?}", def.long);
    }
}

/// hledger reads a year of any length (`--end=10000`); dates here have four
/// digits, so a later year is refused by name rather than misread.
#[test]
fn a_year_after_9999_is_refused_by_name() {
    for flags in [
        &["--end=10000"][..],
        &["--begin=12345-06-07"],
        &["--period=from 2026 to 10000"],
    ] {
        let error = opts(Command::Register, flags, &[]).expect_err("refused");
        assert!(
            error.to_string().contains("years after 9999"),
            "{flags:?}: {error}"
        );
    }
    assert!(opts(Command::Register, &["--end=20260305"], &[]).is_ok());
    let unreadable = opts(Command::Register, &["--end=02026x"], &[]).expect_err("refused");
    assert!(
        !unreadable.to_string().contains("years after 9999"),
        "{unreadable}"
    );
}
