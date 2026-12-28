//! The CSV: one row per figure per day, one file per year.
//!
//! ```text
//! id,date,metric,value,unit,note
//! 2026-12-20 steps,2026-12-20,steps,8421,steps,
//! 2026-12-20T18:00:00 workout:running:time,2026-12-20,workout:running:time,31.2,min,18.00 outdoor
//! ```
//!
//! (The files have no header row.) An update replaces the days it covers and
//! leaves every other line as it is, also one Reporter didn't write.

use ledgeline_core::reports::periods::{days_from_iso, iso_from_days};

use super::HealthError;
use super::data::{Units, data_type, metric};

/// One figure as the app read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `steps`, `workout:running:time`.
    pub metric: String,
    /// The day it counts for, `YYYY-MM-DD`.
    pub day: String,
    /// A workout's start, `YYYY-MM-DDTHH:MM:SS`: tells two a day apart.
    pub start: Option<String>,
    /// In the metric's unit.
    pub value: f64,
    /// `23.10 to 07.02`; may be empty.
    pub note: String,
}

/// All there is of one choice from `from` through `through`.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// A [`super::DataType`]'s id.
    pub data: String,
    pub from: String,
    pub through: String,
    pub rows: Vec<Row>,
}

/// Whether `text` is a real day written `YYYY-MM-DD`.
pub(super) fn is_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, b)| match at {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
        && iso_from_days(days_from_iso(text)) == text
}

/// `value` with at most `decimals`, no trailing zeros.
fn number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    // `-0`: nothing here is below zero but a temperature.
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

fn line(row: &Row, units: Units) -> Result<String, HealthError> {
    let bad = |what: &str| HealthError::Row(format!("{what} of {} on {}", row.metric, row.day));
    let (_, metric) = metric(&row.metric).ok_or_else(|| bad("the name"))?;
    let stamp = row.start.as_deref().unwrap_or(&row.day);
    if !row.value.is_finite() {
        return Err(bad("the value"));
    }
    if !stamp
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'T'))
    {
        return Err(bad("the time"));
    }
    // Nothing that would need quoting, or that hledger would read as a tag.
    if !row
        .note
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'-'))
    {
        return Err(bad("the note"));
    }
    Ok(format!(
        "{stamp} {name},{day},{name},{value},{unit},{note}",
        name = row.metric,
        day = row.day,
        value = number(row.value, metric.unit.decimals()),
        unit = metric.unit.symbol(units),
        note = row.note,
    ))
}

/// A line's date and metric, when it is a row.
fn keys(line: &str) -> Option<(&str, &str)> {
    let mut fields = line.split(',').skip(1);
    let (day, metric) = (fields.next()?, fields.next()?);
    is_day(day).then_some((day, metric))
}

/// The last day `text` has one of Reporter's figures for.
pub(super) fn last_day(text: &str) -> Option<&str> {
    text.lines()
        .filter_map(keys)
        .filter(|(_, name)| metric(name).is_some())
        .map(|(day, _)| day)
        .max()
}

/// What is checked before anything is written, and the years touched.
pub(super) fn years(parts: &[Part]) -> Result<Vec<String>, HealthError> {
    let mut years = Vec::new();
    for part in parts {
        if data_type(&part.data).is_none() {
            return Err(HealthError::Row(format!("no data type {}", part.data)));
        }
        if !is_day(&part.from) || !is_day(&part.through) {
            return Err(HealthError::Row(format!(
                "{} covers no days: {} to {}",
                part.data, part.from, part.through
            )));
        }
        for row in &part.rows {
            let owner = metric(&row.metric).map(|(data, _)| data.id);
            let within = is_day(&row.day)
                && (part.from.as_str()..=part.through.as_str()).contains(&row.day.as_str());
            if owner != Some(part.data.as_str()) || !within {
                return Err(HealthError::Row(format!(
                    "{} on {} is not {}'s from {} to {}",
                    row.metric, row.day, part.data, part.from, part.through
                )));
            }
        }
        // A choice with nothing in it changes nothing (see [`merge`]).
        if part.rows.is_empty() {
            continue;
        }
        let year = |day: &str| day[..4].parse::<u32>().unwrap_or(0);
        years.extend((year(&part.from)..=year(&part.through)).map(|y| format!("{y:04}")));
    }
    years.sort();
    years.dedup();
    Ok(years)
}

/// `text`, the file of `year`, with `parts`' days replaced.
///
/// A part with no rows at all is left alone: iOS doesn't tell an app that
/// reading was refused, so nothing found may mean nothing allowed.
pub(super) fn merge(
    text: &str,
    year: &str,
    parts: &[Part],
    units: Units,
) -> Result<String, HealthError> {
    let parts: Vec<&Part> = parts.iter().filter(|p| !p.rows.is_empty()).collect();
    let replaced = |day: &str, name: &str| {
        metric(name).is_some_and(|(data, _)| {
            parts
                .iter()
                .any(|p| p.data == data.id && (p.from.as_str()..=p.through.as_str()).contains(&day))
        })
    };
    let (mut rows, mut other): (Vec<String>, Vec<&str>) = (Vec::new(), Vec::new());
    for line in text.lines() {
        match keys(line) {
            Some((day, name)) if replaced(day, name) => {}
            Some(_) => rows.push(line.to_string()),
            None => other.push(line),
        }
    }
    for row in parts.iter().flat_map(|p| &p.rows) {
        if row.day.starts_with(year) {
            rows.push(line(row, units)?);
        }
    }
    // By day, then metric, then id: a level's last reading has to come last.
    rows.sort_by(|a, b| (keys(a), a).cmp(&(keys(b), b)));
    rows.dedup();
    Ok(other
        .into_iter()
        .chain(rows.iter().map(String::as_str))
        .flat_map(|line| [line, "\n"])
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(metric: &str, day: &str, value: f64) -> Row {
        Row {
            metric: metric.into(),
            day: day.into(),
            start: None,
            value,
            note: String::new(),
        }
    }

    fn part(data: &str, from: &str, through: &str, rows: Vec<Row>) -> Part {
        Part {
            data: data.into(),
            from: from.into(),
            through: through.into(),
            rows,
        }
    }

    fn merged(text: &str, parts: &[Part]) -> String {
        years(parts).expect("valid");
        merge(text, "2026", parts, Units::Us).expect("merges")
    }

    #[test]
    fn todays_row_moves_and_older_ones_stay() {
        let old = "2026-12-01 steps,2026-12-01,steps,5000,steps,\n\
                   2026-12-20 sleep:deep,2026-12-20,sleep:deep,1.1,h,x\n\
                   2026-12-20 steps,2026-12-20,steps,1200,steps,\n";
        let new = part(
            "steps",
            "2026-12-07",
            "2026-12-20",
            vec![row("steps", "2026-12-20", 8421.4)],
        );
        assert_eq!(
            merged(old, std::slice::from_ref(&new)),
            "2026-12-01 steps,2026-12-01,steps,5000,steps,\n\
             2026-12-20 sleep:deep,2026-12-20,sleep:deep,1.1,h,x\n\
             2026-12-20 steps,2026-12-20,steps,8421,steps,\n"
        );
        let once = merged(old, std::slice::from_ref(&new));
        assert_eq!(merged(&once, &[new]), once, "again changes nothing");
    }

    #[test]
    fn nothing_read_takes_nothing_away() {
        let old = "2026-12-20 steps,2026-12-20,steps,1200,steps,\n";
        assert_eq!(
            merged(old, &[part("steps", "2026-12-07", "2026-12-20", vec![])]),
            old
        );
    }

    #[test]
    fn a_figure_that_is_gone_goes_when_others_of_its_choice_are_there() {
        let old = "2026-12-20 awake,2026-12-20,awake,0.5,h,\n";
        let new = part(
            "sleep",
            "2026-12-19",
            "2026-12-20",
            vec![row("sleep:core", "2026-12-20", 4.0)],
        );
        assert_eq!(
            merged(old, &[new]),
            "2026-12-20 sleep:core,2026-12-20,sleep:core,4,h,\n"
        );
    }

    #[test]
    fn a_line_reporter_didnt_write_stays() {
        let old = "# mine\n2026-12-20 mood,2026-12-20,mood,4,pts,\n";
        let new = part(
            "steps",
            "2026-12-20",
            "2026-12-20",
            vec![row("steps", "2026-12-20", 1.0)],
        );
        assert_eq!(
            merged(old, &[new]),
            "# mine\n2026-12-20 mood,2026-12-20,mood,4,pts,\n\
             2026-12-20 steps,2026-12-20,steps,1,steps,\n"
        );
    }

    #[test]
    fn two_workouts_a_day_are_two_rows_in_order() {
        let at = |time: &str, value: f64| Row {
            start: Some(format!("2026-12-20T{time}")),
            note: "18.00 outdoor".into(),
            ..row("workout:running:hr_avg", "2026-12-20", value)
        };
        let new = part(
            "workouts",
            "2026-12-20",
            "2026-12-20",
            vec![at("18:00:00", 141.26), at("07:30:00", 120.0)],
        );
        assert_eq!(
            merged("", &[new]),
            "2026-12-20T07:30:00 workout:running:hr_avg,2026-12-20,workout:running:hr_avg,120,bpm,18.00 outdoor\n\
             2026-12-20T18:00:00 workout:running:hr_avg,2026-12-20,workout:running:hr_avg,141.3,bpm,18.00 outdoor\n"
        );
    }

    #[test]
    fn a_new_year_is_a_second_file() {
        let new = part(
            "steps",
            "2026-12-20",
            "2027-01-02",
            vec![
                row("steps", "2026-12-31", 1.0),
                row("steps", "2027-01-01", 2.0),
            ],
        );
        assert_eq!(
            years(std::slice::from_ref(&new)).expect("valid"),
            ["2026", "2027"]
        );
        let of =
            |year: &str| merge("", year, std::slice::from_ref(&new), Units::Us).expect("merges");
        assert_eq!(of("2026").lines().count(), 1);
        assert!(of("2027").contains("2027-01-01 steps"));
    }

    #[test]
    fn what_would_break_the_file_is_refused() {
        let day = "2026-12-20";
        let with = |change: &dyn Fn(&mut Row)| {
            let mut bad = row("steps", day, 1.0);
            change(&mut bad);
            let parts = [part("steps", day, day, vec![bad])];
            years(&parts).and_then(|_| merge("", "2026", &parts, Units::Us))
        };
        assert!(with(&|_| {}).is_ok());
        assert!(with(&|r| r.value = f64::NAN).is_err());
        assert!(with(&|r| r.note = "a,b".into()).is_err());
        assert!(with(&|r| r.note = "a\nb".into()).is_err());
        assert!(with(&|r| r.start = Some("x,y".into())).is_err());
        assert!(with(&|r| r.metric = "sleep:core".into()).is_err());
        assert!(with(&|r| r.day = "2026-12-21".into()).is_err());
        assert!(years(&[part("steps", "2026-02-30", day, vec![])]).is_err());
        assert!(years(&[part("mood", day, day, vec![])]).is_err());
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(number(62.5, 1), "62.5");
        assert_eq!(number(100.0, 0), "100");
        assert_eq!(number(100.0, 2), "100");
        assert_eq!(number(-0.001, 2), "0");
        assert_eq!(number(1.0416, 3), "1.042");
    }
}
