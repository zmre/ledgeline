//! Quick log: one line, `3.1 run type:trail yesterday`, read
//! into a [`LogRequest`] for the Track area's `⌘L` box and the CLI.
//!
//! Words, in any order:
//!
//! - **the tracker**: its account name, an alias, or a `:`-boundary suffix
//!   (`run`, `fitness:run`), which must name one tracker. Account names with
//!   spaces work (the longest run of words that names one wins);
//! - **a value**: a number (`3.1`, `-2`), optionally with the tracker's unit
//!   attached or next (`3.1mi`, `3.1 mi`); for a duration also `45m`,
//!   `1h30m`, `1.5h`, or a time range `9:00-10:30` (a timeclock session).
//!   A check needs none;
//! - **tags**: `name:value` (a word with `:` that names no tracker);
//! - **a date**: `today`, `yesterday`, a weekday (`mon`, `monday`: the most
//!   recent one, today included), a month and day (`12-03` or `12/03`: the
//!   most recent one, today included), or `YYYY-MM-DD`; when none, the
//!   caller's default ([`Options::date`]), else today;
//! - **a note**: anything after a `;` (`3.1 run ; hill loop`).
//!
//! Any other word is an error, so a typo never slips into the books as
//! note text. A word right after the number must be the tracker's unit (or
//! a plain alias of its commodity): `bike 12 mi` on a km tracker is refused
//! rather than logged as 12 km. hledger itself would take `12 mi` on that
//! account as a second commodity (its `bal` shows two lines; only `check
//! commodities` or `-s` flags an undeclared one), so the check is here.
//!
//! No clock: the caller passes today's date.

use ledgeline_core::Dec;

use super::TrackError;
use super::entry::{LogRequest, Value};
use super::model::{Kind, Tracker, Trackers};
use crate::render::dates::Day;

/// A quick-log line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickLog {
    /// The tracker's account.
    pub tracker: String,
    /// What it records.
    pub value: Value,
    /// ISO `YYYY-MM-DD`.
    pub date: String,
    /// Tags, in the order typed.
    pub tags: Vec<(String, String)>,
    /// The note (may be empty).
    pub note: String,
}

impl QuickLog {
    /// The entry to [`log`](super::log).
    #[must_use]
    pub fn request(&self) -> LogRequest {
        LogRequest {
            tracker: self.tracker.clone(),
            value: self.value.clone(),
            date: self.date.clone(),
            tags: self.tags.clone(),
            note: self.note.clone(),
        }
    }
}

/// One word of the line, classified before the tracker is known.
#[derive(Debug, Clone, PartialEq)]
enum Word<'a> {
    Date(String),
    Tag(&'a str, &'a str),
    /// A number and whatever follows it in the same word (`mi`, `h30m`).
    Number(Dec, &'a str),
    Range(u32, u32),
    Text(&'a str),
}

/// What [`parse_with`] is told besides the line.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    /// The tracker, already chosen (a quick-log favourite): the line then
    /// holds only the value, tags, date and note.
    pub tracker: Option<&'a str>,
    /// The date when the line names none (the logger's date chip, already
    /// read by [`date`]); today when `None`.
    pub date: Option<&'a str>,
}

/// Read `line` against `trackers`, with `today` (`YYYY-MM-DD`) for relative
/// dates.
///
/// # Errors
/// As [`parse_with`].
pub fn parse(line: &str, trackers: &Trackers, today: &str) -> Result<QuickLog, TrackError> {
    parse_with(line, trackers, today, Options::default())
}

/// [`parse`], with the tracker chosen already or a default date.
///
/// # Errors
/// [`TrackError::Unknown`]/[`TrackError::Ambiguous`] for the tracker;
/// [`TrackError::Invalid`] for a missing or unreadable value, a unit that
/// isn't the tracker's, two values or two dates.
pub fn parse_with(
    line: &str,
    trackers: &Trackers,
    today: &str,
    options: Options<'_>,
) -> Result<QuickLog, TrackError> {
    let today_day =
        Day::parse(today).ok_or_else(|| TrackError::Invalid(format!("`{today}` is not a date")))?;
    let default_date = match options.date {
        Some(text) => Day::parse(text)
            .filter(|_| text.len() == 10)
            .ok_or_else(|| TrackError::Invalid(format!("`{text}` is not a date")))?,
        None => today_day,
    };
    let (words_part, note_part) = match line.split_once(';') {
        Some((words, note)) => (words, note.trim()),
        None => (line, ""),
    };
    let names_tracker = |word: &str| trackers.find(word).is_ok();
    let words: Vec<Word<'_>> = words_part
        .split_whitespace()
        .map(|word| classify(word, today_day, &names_tracker))
        .collect();

    // The tracker: the longest run of text words that names exactly one.
    let texts: Vec<(usize, &str)> = words
        .iter()
        .enumerate()
        .filter_map(|(at, w)| match w {
            Word::Text(t) => Some((at, *t)),
            _ => None,
        })
        .collect();
    let mut first_error = None;
    let mut found: Option<(&Tracker, Vec<usize>)> = match options.tracker {
        Some(name) => Some((trackers.find(name)?, Vec::new())),
        None => None,
    };
    'search: for start in 0..texts.len() {
        if found.is_some() {
            break;
        }
        for end in (start + 1..=texts.len()).rev() {
            let run = &texts[start..end];
            // Only adjacent words make one name.
            if run.windows(2).any(|pair| pair[1].0 != pair[0].0 + 1) {
                continue;
            }
            let name = run.iter().map(|(_, t)| *t).collect::<Vec<_>>().join(" ");
            match trackers.find(&name) {
                Ok(tracker) => {
                    found = Some((tracker, run.iter().map(|(at, _)| *at).collect()));
                    break 'search;
                }
                Err(error @ TrackError::Ambiguous { .. }) => {
                    first_error.get_or_insert(error);
                }
                Err(_) => {}
            }
        }
    }
    let Some((tracker, used)) = found else {
        return Err(first_error.unwrap_or_else(|| {
            TrackError::Unknown(
                texts
                    .first()
                    .map(|(_, t)| (*t).to_string())
                    .unwrap_or_default(),
            )
        }));
    };

    let mut value: Option<Value> = None;
    let mut date: Option<String> = None;
    let mut tags = Vec::new();
    let mut skip_unit_at: Option<usize> = None;
    for (at, word) in words.iter().enumerate() {
        if used.contains(&at) || skip_unit_at == Some(at) {
            continue;
        }
        match word {
            Word::Date(d) if date.is_none() => date = Some(d.clone()),
            Word::Tag(name, v) => tags.push(((*name).to_string(), (*v).to_string())),
            Word::Number(n, suffix) if value.is_none() => {
                let unit_next = match words.get(at + 1) {
                    Some(Word::Text(next)) if suffix.is_empty() && !used.contains(&(at + 1)) => {
                        if !is_unit(tracker, next) {
                            return Err(not_the_unit(tracker, next));
                        }
                        Some(at + 1)
                    }
                    _ => None,
                };
                let suffix = match unit_next {
                    Some(next) => {
                        skip_unit_at = Some(next);
                        match &words[next] {
                            Word::Text(t) => *t,
                            _ => "",
                        }
                    }
                    None => suffix,
                };
                value = Some(number_value(tracker, *n, suffix)?);
            }
            Word::Range(start, end) if value.is_none() => {
                if tracker.kind != Kind::Duration {
                    return Err(TrackError::Invalid(format!(
                        "{} is a {} tracker; a time range is for durations",
                        tracker.account, tracker.kind
                    )));
                }
                value = Some(Value::Span {
                    start: *start,
                    end: *end,
                });
            }
            Word::Date(_) => {
                return Err(TrackError::Invalid("two dates; give one".to_string()));
            }
            Word::Number(..) | Word::Range(..) => {
                return Err(TrackError::Invalid("two values; give one".to_string()));
            }
            Word::Text(t) => {
                return Err(TrackError::Invalid(format!(
                    "`{t}` is not a tracker, value, tag or date; put a note after `;`"
                )));
            }
        }
    }
    let value = match value {
        Some(value) => value,
        None if tracker.kind == Kind::Check => Value::Check,
        None => {
            return Err(TrackError::Invalid(format!(
                "how much? {} is a {} tracker",
                tracker.account, tracker.kind
            )));
        }
    };
    let note = note_part.to_string();
    Ok(QuickLog {
        tracker: tracker.account.clone(),
        value,
        date: date.unwrap_or_else(|| default_date.iso()),
        tags,
        note,
    })
}

/// A value typed on its own for `tracker` (the CLI's `log TRACKER VALUE`):
/// as in a quick-log line (`3.1`, `3.1 mi`, `45m`, `9:00-10:30`), plus
/// `1`, `x`, `done` or `yes` for a check.
///
/// # Errors
/// [`TrackError::Invalid`] for anything else.
pub fn value(tracker: &Tracker, text: &str) -> Result<Value, TrackError> {
    let text = text.trim();
    if tracker.kind == Kind::Check
        && ["1", "x", "done", "yes", "y"]
            .iter()
            .any(|word| word.eq_ignore_ascii_case(text))
    {
        return Ok(Value::Check);
    }
    let unreadable =
        || TrackError::Invalid(format!("`{text}` is not a value for {}", tracker.account));
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        [range] if tracker.kind == Kind::Duration && time_range(range).is_some() => {
            let (start, end) = time_range(range).ok_or_else(unreadable)?;
            Ok(Value::Span { start, end })
        }
        [number] => {
            let (n, suffix) = leading_number(number).ok_or_else(unreadable)?;
            number_value(tracker, n, suffix)
        }
        [number, unit] => {
            let (n, suffix) = leading_number(number).ok_or_else(unreadable)?;
            if !suffix.is_empty() {
                return Err(unreadable());
            }
            if !is_unit(tracker, unit) {
                return Err(not_the_unit(tracker, unit));
            }
            number_value(tracker, n, unit)
        }
        _ => Err(unreadable()),
    }
    .map(|value| match (&value, tracker.kind) {
        (Value::Number(n), Kind::Check) if *n == Dec::new(1, 0) => Value::Check,
        _ => value,
    })
}

/// A date word as a quick-log line reads one (`today`, `yesterday`, a
/// weekday, `YYYY-MM-DD`), with `today` given; `None` when it isn't one.
#[must_use]
pub fn date(word: &str, today: &str) -> Option<String> {
    date_word(word.trim(), Day::parse(today)?)
}

fn classify<'a>(word: &'a str, today: Day, names_tracker: &dyn Fn(&str) -> bool) -> Word<'a> {
    if let Some(date) = date_word(word, today) {
        return Word::Date(date);
    }
    if let Some((start, end)) = time_range(word) {
        return Word::Range(start, end);
    }
    if let Some((number, rest)) = leading_number(word) {
        return Word::Number(number, rest);
    }
    if let Some((name, value)) = word.split_once(':')
        && ledgeline_core::time::is_tag_name(name)
        && !names_tracker(word)
    {
        return Word::Tag(name, value);
    }
    Word::Text(word)
}

/// `today`, `yesterday`, a weekday name (the latest on or before today), a
/// month and day (`12-03`, `12/3`: the latest on or before today), or an ISO
/// date. Shared with the money parser ([`super::money`]).
pub(crate) fn date_word(word: &str, today: Day) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    match lower.as_str() {
        "today" => return Some(today.iso()),
        "yesterday" => return Some(today.plus(-1).iso()),
        _ => {}
    }
    const DAYS: [[&str; 3]; 7] = [
        ["mon", "monday", "mon"],
        ["tue", "tuesday", "tues"],
        ["wed", "wednesday", "wed"],
        ["thu", "thursday", "thurs"],
        ["fri", "friday", "fri"],
        ["sat", "saturday", "sat"],
        ["sun", "sunday", "sun"],
    ];
    if let Some(weekday) = DAYS
        .iter()
        .position(|names| names.contains(&lower.as_str()))
    {
        let back = (i64::from(today.weekday()) - weekday as i64).rem_euclid(7);
        return Some(today.plus(-back).iso());
    }
    if let Some(day) = month_day(word, today) {
        return Some(day.iso());
    }
    (word.len() == 10)
        .then(|| Day::parse(word))
        .flatten()
        .map(Day::iso)
}

/// `MM-DD` or `MM/DD` (one or two digits each): that day in today's year,
/// else the year before when it is still to come.
fn month_day(word: &str, today: Day) -> Option<Day> {
    let (month, day) = word.split_once(['-', '/'])?;
    let short =
        |part: &str| (1..=2).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    if !short(month) || !short(day) {
        return None;
    }
    let (month, day): (u32, u32) = (month.parse().ok()?, day.parse().ok()?);
    let (year, ..) = today.ymd();
    let at = |year: i64| {
        let iso = format!("{year:04}-{month:02}-{day:02}");
        // `Day::parse` refuses a day the month doesn't have.
        Day::parse(&iso).filter(|d| d.iso() == iso)
    };
    match at(year)? {
        this if this <= today => Some(this),
        // Still to come this year: last year's, if that year has it (29 Feb).
        _ => at(year - 1),
    }
}

/// `H:MM-H:MM` (24-hour) as seconds after midnight.
fn time_range(word: &str) -> Option<(u32, u32)> {
    let (start, end) = word.split_once('-')?;
    Some((clock(start)?, clock(end)?))
}

fn clock(text: &str) -> Option<u32> {
    let (h, m) = text.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && text.len() <= 5).then_some(h * 3600 + m * 60)
}

/// A word's leading number (`3.1`, `-2`, `.5`) and the rest of the word.
fn leading_number(word: &str) -> Option<(Dec, &str)> {
    let end = word
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && matches!(c, '-' | '+'))))
        .map_or(word.len(), |(i, _)| i);
    let digits = &word[..end];
    if !digits.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let number = Dec::parse(digits.trim_start_matches('+'), '.').ok()?;
    Some((number, &word[end..]))
}

/// Whether `word` is `tracker`'s unit (or a duration's hour/minute word).
fn is_unit(tracker: &Tracker, word: &str) -> bool {
    names_unit(tracker, word) || (tracker.kind == Kind::Duration && duration_unit(word).is_some())
}

/// Whether `word` is the tracker's unit or a plain alias of it.
fn names_unit(tracker: &Tracker, word: &str) -> bool {
    tracker
        .unit
        .iter()
        .chain(&tracker.unit_aliases)
        .any(|unit| unit.eq_ignore_ascii_case(word))
}

/// `word` after a number isn't the tracker's unit.
pub(super) fn not_the_unit(tracker: &Tracker, word: &str) -> TrackError {
    TrackError::Invalid(match tracker.unit.as_deref() {
        Some(unit) => format!(
            "`{word}` is not {}'s unit; it is counted in {unit} (put a note after `;`)",
            tracker.account
        ),
        None => format!(
            "`{word}` is not a unit of {}, which counts plain numbers (put a note after `;`)",
            tracker.account
        ),
    })
}

/// Minutes per unit for `h`/`m` words.
pub(super) fn duration_unit(word: &str) -> Option<i128> {
    match word.to_ascii_lowercase().as_str() {
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(60),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(1),
        _ => None,
    }
}

/// The value of `number` followed by `suffix` for `tracker`.
fn number_value(tracker: &Tracker, number: Dec, suffix: &str) -> Result<Value, TrackError> {
    if suffix.is_empty() || names_unit(tracker, suffix) {
        return Ok(Value::Number(number));
    }
    if tracker.kind == Kind::Duration
        && let Some(per) = minutes_per_unit(tracker)
        && let Some(minutes) = duration_minutes(number, suffix)
        && let Ok((duration, _)) = minutes.div(Dec::new(per, 0), 6)
    {
        return Ok(Value::Number(duration.normalized()));
    }
    Err(not_the_unit(tracker, suffix))
}

/// The minutes in one of a duration tracker's unit (hours when it has none),
/// or `None` when it counts something a time can't be turned into.
pub(super) fn minutes_per_unit(tracker: &Tracker) -> Option<i128> {
    tracker.unit.as_deref().map_or(Some(60), duration_unit)
}

/// `1h30m`, `45m`, `1.5h` (after the leading number) as minutes.
fn duration_minutes(first: Dec, suffix: &str) -> Option<Dec> {
    let mut minutes = Dec::zero();
    let mut number = Some(first);
    let mut rest = suffix;
    while !rest.is_empty() {
        let n = match number.take() {
            Some(n) => n,
            None => {
                let (n, after) = leading_number(rest)?;
                rest = after;
                n
            }
        };
        let unit_end = rest
            .char_indices()
            .find(|(_, c)| !c.is_ascii_alphabetic())
            .map_or(rest.len(), |(i, _)| i);
        let per = duration_unit(&rest[..unit_end])?;
        minutes = minutes.add(n.mul(Dec::new(per, 0)).ok()?).ok()?;
        rest = &rest[unit_end..];
    }
    Some(minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::parse::parse_journal;

    const BOOKS: &str = "\
commodity 1.0 km  ; alias: kms
account fitness:run        ; track: sum, unit: mi
account fitness:bike       ; track: sum, unit: km
account body:weight        ; track: level, unit: lb
account habits:meditate    ; track: check
account habits:read book   ; track: check
account projects:writing   ; track: duration
account mood               ; track: score, scale: 1-5
account work:run           ; track: sum
";

    fn trackers() -> Trackers {
        Trackers::read(&parse_journal(BOOKS, "books.journal").expect("parses"))
    }

    fn quick(line: &str) -> Result<QuickLog, TrackError> {
        // 2026-12-07 is a Monday.
        parse(line, &trackers(), "2026-12-07")
    }

    #[test]
    fn the_plan_example() {
        let log = quick("3.1 fitness:run type:trail yesterday").expect("reads");
        assert_eq!(
            log,
            QuickLog {
                tracker: "fitness:run".into(),
                value: Value::Number(Dec::new(31, 1)),
                date: "2026-12-06".into(),
                tags: vec![("type".into(), "trail".into())],
                note: String::new(),
            }
        );
    }

    #[test]
    fn an_ambiguous_leaf_is_refused_with_its_candidates() {
        let error = quick("3.1 run").expect_err("two runs");
        assert!(
            matches!(&error, TrackError::Ambiguous { candidates, .. } if candidates == &["fitness:run", "work:run"]),
            "{error}"
        );
    }

    #[test]
    fn units_attached_or_next_and_a_note() {
        let log = quick("bike 12.5km ; to the lake").expect("reads");
        assert_eq!(log.tracker, "fitness:bike");
        assert_eq!(log.value, Value::Number(Dec::new(125, 1)));
        assert_eq!(log.note, "to the lake");
        let log = quick("weight 181 lb ; after breakfast").expect("reads");
        assert_eq!(log.value, Value::Number(Dec::new(181, 0)));
        assert_eq!(log.note, "after breakfast");
        // A word after the number that isn't the unit is refused, attached
        // or not, naming the unit; so is any other stray word.
        for line in ["bike 12 mi", "bike 12mi"] {
            let error = quick(line).expect_err(line).to_string();
            assert!(error.contains("counted in km"), "{error}");
        }
        assert!(quick("bike 12 km to the lake").is_err());
        assert!(quick("mood 4 tired").is_err());
        assert_eq!(quick("mood 4 ; tired").expect("reads").note, "tired");
        // A plain alias of the unit's commodity is the unit.
        assert_eq!(
            quick("bike 3 kms").expect("alias").value,
            Value::Number(Dec::new(3, 0))
        );
    }

    #[test]
    fn checks_need_no_value_and_names_may_have_spaces() {
        let log = quick("read book fri").expect("reads");
        assert_eq!(log.tracker, "habits:read book");
        assert_eq!(log.value, Value::Check);
        assert_eq!(log.date, "2026-12-04");
        assert_eq!(quick("meditate monday").expect("reads").date, "2026-12-07");
        assert_eq!(quick("meditate sun").expect("reads").date, "2026-12-06");
    }

    #[test]
    fn durations_in_hours_minutes_and_ranges() {
        let hours = |line: &str| match quick(line).expect("reads").value {
            Value::Number(n) => n,
            other => panic!("{other:?}"),
        };
        assert_eq!(hours("writing 45m"), Dec::new(75, 2));
        assert_eq!(hours("writing 1h30m"), Dec::new(15, 1));
        assert_eq!(hours("writing 1.5 h"), Dec::new(15, 1));
        assert_eq!(hours("writing 2"), Dec::new(2, 0));
        assert_eq!(
            quick("writing 9:00-10:30").expect("reads").value,
            Value::Span {
                start: 9 * 3600,
                end: 10 * 3600 + 1800
            }
        );
        assert!(quick("mood 9:00-10:30").is_err());
    }

    #[test]
    fn a_value_on_its_own() {
        let trackers = trackers();
        let get = |name: &str| trackers.find(name).expect("tracker").clone();
        assert_eq!(
            value(&get("meditate"), "done").expect("check"),
            Value::Check
        );
        assert_eq!(value(&get("meditate"), "1").expect("check"), Value::Check);
        assert!(value(&get("meditate"), "2").is_ok_and(|v| v == Value::Number(Dec::new(2, 0))));
        assert_eq!(
            value(&get("fitness:run"), "3.1 mi").expect("unit next"),
            Value::Number(Dec::new(31, 1))
        );
        assert!(value(&get("fitness:run"), "3.1 km").is_err());
        assert_eq!(
            value(&get("writing"), "1h30m").expect("duration"),
            Value::Number(Dec::new(15, 1))
        );
        assert!(matches!(
            value(&get("writing"), "9:00-9:45"),
            Ok(Value::Span { .. })
        ));
        assert!(value(&get("mood"), "9:00-9:45").is_err());
        assert_eq!(
            date("yesterday", "2026-12-07").as_deref(),
            Some("2026-12-06")
        );
        assert_eq!(date("someday", "2026-12-07"), None);
    }

    #[test]
    fn month_and_day_dates_are_the_latest_on_or_before_today() {
        assert_eq!(quick("mood 4 12-03").expect("reads").date, "2026-12-03");
        assert_eq!(quick("mood 4 12/3").expect("reads").date, "2026-12-03");
        assert_eq!(quick("mood 4 12-07").expect("reads").date, "2026-12-07");
        // Still to come this year: last year's.
        assert_eq!(quick("mood 4 12-25").expect("reads").date, "2025-12-25");
        assert_eq!(quick("mood 4 1-2").expect("reads").date, "2026-01-02");
        // 2026 has no 29 February.
        assert_eq!(date("02-29", "2026-12-07"), None);
        assert_eq!(date("02-29", "2028-03-01").as_deref(), Some("2028-02-29"));
        assert_eq!(date("13-01", "2026-12-07"), None);
        assert_eq!(date("12-32", "2026-12-07"), None);
        assert_eq!(date("123-1", "2026-12-07"), None);
    }

    #[test]
    fn a_chosen_tracker_and_a_default_date() {
        let trackers = trackers();
        let options = Options {
            tracker: Some("fitness:run"),
            date: Some("2026-12-01"),
        };
        let log = parse_with("3.1", &trackers, "2026-12-07", options).expect("reads");
        assert_eq!(log.tracker, "fitness:run");
        assert_eq!(log.value, Value::Number(Dec::new(31, 1)));
        assert_eq!(log.date, "2026-12-01");
        // The line's own date wins over the default.
        let log = parse_with("3.1 yesterday", &trackers, "2026-12-07", options).expect("reads");
        assert_eq!(log.date, "2026-12-06");
        // A chosen check needs nothing typed.
        let check = Options {
            tracker: Some("meditate"),
            date: None,
        };
        assert_eq!(
            parse_with("", &trackers, "2026-12-07", check)
                .expect("reads")
                .value,
            Value::Check
        );
        // Words left over are still refused.
        assert!(parse_with("3.1 run", &trackers, "2026-12-07", options).is_err());
        assert!(
            parse_with(
                "3.1",
                &trackers,
                "2026-12-07",
                Options {
                    tracker: Some("nope"),
                    date: None
                }
            )
            .is_err()
        );
    }

    #[test]
    fn dates_and_errors() {
        assert_eq!(
            quick("mood 4 2026-11-30").expect("reads").date,
            "2026-11-30"
        );
        assert!(matches!(quick("mood"), Err(TrackError::Invalid(_))));
        assert!(matches!(quick("mood 4 5"), Err(TrackError::Invalid(_))));
        assert!(matches!(
            quick("mood 4 today yesterday"),
            Err(TrackError::Invalid(_))
        ));
        assert!(matches!(quick("swim 3"), Err(TrackError::Unknown(_))));
    }
}
