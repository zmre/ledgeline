//! CSV dates: the `date-format` patterns hledger accepts, and its default
//! formats when there is none.
//!
//! hledger parses CSV dates with Haskell's `time` library (`parseTimeM`),
//! which reads strptime-style patterns. What it was seen to accept:
//!
//! - With no `date-format`: `YYYY-MM-DD`, `YYYY/MM/DD` or `YYYY.MM.DD`, one
//!   separator throughout, month and day of one or two digits, and nothing
//!   else (no time).
//! - `%d`, `%m`, `%H`, `%M`, `%S`, `%I` and `%y` read exactly two digits and
//!   `%Y` four; a `-` modifier (`%-d`) reads one or two digits instead; `%e`,
//!   `%k`, `%l` (and a `_` modifier) allow leading spaces before one or two
//!   digits.
//! - `%b`/`%h` read an English month abbreviation and `%B` a full month
//!   name, in any case, and each only its own form.
//! - `%y` puts 69–99 in the 1900s and 00–68 in the 2000s.
//! - A format with no year gives 1970, as `parseTimeM` does; no month or day
//!   gives 1.
//! - A time of day is read and ignored. The value must be read completely.
//! - An impossible date (February 30th) is not a date.
//!
//! Time zones (`%z`, `%Z`) and the `timezone` rule are refused by the
//! caller: hledger converts zoned date-times to the computer's own time
//! zone, so its answer depends on the machine it runs on.

/// One compiled `date-format`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateFormat {
    items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Literal(char),
    Space,
    Number {
        field: Field,
        width: usize,
        pad: Pad,
    },
    MonthAbbrev,
    MonthFull,
    WeekdayAbbrev,
    WeekdayFull,
    AmPm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Year,
    YearOfCentury,
    Century,
    Month,
    Day,
    DayOfYear,
    Hour,
    Hour12,
    Minute,
    Second,
    WeekdayNumber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pad {
    /// Exactly `width` digits.
    Zero,
    /// One to `width` digits.
    None,
    /// Leading spaces, then one to `width` digits.
    Space,
}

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

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

impl DateFormat {
    /// Compile a `date-format` value.
    ///
    /// # Errors
    ///
    /// A message naming a directive this reader does not support, a time
    /// zone, or a dangling `%`.
    pub fn compile(format: &str) -> Result<Self, String> {
        let mut items = Vec::new();
        let mut chars = format.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                items.push(if c.is_whitespace() {
                    Item::Space
                } else {
                    Item::Literal(c)
                });
                continue;
            }
            let mut pad = None;
            while let Some(&modifier) = chars.peek() {
                match modifier {
                    '-' => pad = Some(Pad::None),
                    '_' => pad = Some(Pad::Space),
                    '0' => pad = Some(Pad::Zero),
                    '^' | '#' => {}
                    _ => break,
                }
                chars.next();
            }
            let directive = chars
                .next()
                .ok_or_else(|| "the date format ends with a lone %".to_string())?;
            let number = |field, width, default| Item::Number {
                field,
                width,
                pad: pad.unwrap_or(default),
            };
            match directive {
                'Y' => items.push(number(Field::Year, 4, Pad::Zero)),
                'y' => items.push(number(Field::YearOfCentury, 2, Pad::Zero)),
                'C' => items.push(number(Field::Century, 2, Pad::Zero)),
                'm' => items.push(number(Field::Month, 2, Pad::Zero)),
                'd' => items.push(number(Field::Day, 2, Pad::Zero)),
                'e' => items.push(number(Field::Day, 2, Pad::Space)),
                'j' => items.push(number(Field::DayOfYear, 3, Pad::Zero)),
                'H' => items.push(number(Field::Hour, 2, Pad::Zero)),
                'k' => items.push(number(Field::Hour, 2, Pad::Space)),
                'I' => items.push(number(Field::Hour12, 2, Pad::Zero)),
                'l' => items.push(number(Field::Hour12, 2, Pad::Space)),
                'M' => items.push(number(Field::Minute, 2, Pad::Zero)),
                'S' => items.push(number(Field::Second, 2, Pad::Zero)),
                'u' | 'w' => items.push(number(Field::WeekdayNumber, 1, Pad::Zero)),
                'b' | 'h' => items.push(Item::MonthAbbrev),
                'B' => items.push(Item::MonthFull),
                'a' => items.push(Item::WeekdayAbbrev),
                'A' => items.push(Item::WeekdayFull),
                'p' | 'P' => items.push(Item::AmPm),
                'F' => items.extend(Self::compile("%Y-%m-%d")?.items),
                'D' => items.extend(Self::compile("%m/%d/%y")?.items),
                'T' => items.extend(Self::compile("%H:%M:%S")?.items),
                'R' => items.extend(Self::compile("%H:%M")?.items),
                '%' => items.push(Item::Literal('%')),
                'n' | 't' => items.push(Item::Space),
                'z' | 'Z' | 'E' => {
                    return Err(
                        "time zones in a date-format are not supported: hledger converts \
                         them to the computer's own time zone"
                            .into(),
                    );
                }
                other => {
                    return Err(format!(
                        "the date format directive %{other} is not supported"
                    ));
                }
            }
        }
        Ok(Self { items })
    }

    /// The date `value` holds in this format, as (year, month, day).
    #[must_use]
    pub fn parse(&self, value: &str) -> Option<(i32, u32, u32)> {
        let mut parts = Parts::default();
        let rest = self.items.iter().try_fold(value.trim(), |rest, item| {
            read_item(*item, rest, &mut parts)
        })?;
        if !rest.trim().is_empty() {
            return None;
        }
        parts.date()
    }
}

#[derive(Default)]
struct Parts {
    year: Option<i32>,
    year_of_century: Option<i32>,
    century: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    day_of_year: Option<u32>,
}

impl Parts {
    fn date(&self) -> Option<(i32, u32, u32)> {
        let year = match (self.year, self.century, self.year_of_century) {
            (Some(year), _, _) => year,
            (None, Some(century), Some(yy)) => century * 100 + yy,
            (None, Some(century), None) => century * 100,
            (None, None, Some(yy)) if yy >= 69 => 1900 + yy,
            (None, None, Some(yy)) => 2000 + yy,
            (None, None, None) => 1970,
        };
        if let Some(ordinal) = self.day_of_year {
            return from_ordinal(year, ordinal);
        }
        let month = self.month.unwrap_or(1);
        let day = self.day.unwrap_or(1);
        valid(year, month, day).then_some((year, month, day))
    }
}

fn read_item<'v>(item: Item, rest: &'v str, parts: &mut Parts) -> Option<&'v str> {
    match item {
        Item::Literal(c) => {
            let next = rest.chars().next()?;
            (next == c || next.to_lowercase().eq(c.to_lowercase()))
                .then(|| &rest[next.len_utf8()..])
        }
        Item::Space => Some(rest.trim_start()),
        Item::Number { field, width, pad } => {
            let (n, rest) = read_number(rest, width, pad)?;
            let n = i32::try_from(n).ok()?;
            let small = u32::try_from(n).ok()?;
            match field {
                Field::Year => parts.year = Some(n),
                Field::YearOfCentury => parts.year_of_century = Some(n),
                Field::Century => parts.century = Some(n),
                Field::Month => parts.month = Some(small),
                Field::Day => parts.day = Some(small),
                Field::DayOfYear => parts.day_of_year = Some(small),
                Field::Hour => (small <= 23).then_some(())?,
                Field::Hour12 => (1..=12).contains(&small).then_some(())?,
                Field::Minute => (small <= 59).then_some(())?,
                Field::Second => (small <= 60).then_some(())?,
                Field::WeekdayNumber => (small <= 7).then_some(())?,
            }
            Some(rest)
        }
        Item::MonthAbbrev => {
            let (index, rest) = read_name(rest, &MONTHS, true)?;
            parts.month = Some(u32::try_from(index).ok()? + 1);
            Some(rest)
        }
        Item::MonthFull => {
            let (index, rest) = read_name(rest, &MONTHS, false)?;
            parts.month = Some(u32::try_from(index).ok()? + 1);
            Some(rest)
        }
        Item::WeekdayAbbrev => read_name(rest, &WEEKDAYS, true).map(|(_, rest)| rest),
        Item::WeekdayFull => read_name(rest, &WEEKDAYS, false).map(|(_, rest)| rest),
        Item::AmPm => {
            let head = rest.get(..2)?;
            (head.eq_ignore_ascii_case("am") || head.eq_ignore_ascii_case("pm")).then(|| &rest[2..])
        }
    }
}

fn read_number(rest: &str, width: usize, pad: Pad) -> Option<(u32, &str)> {
    let rest = if pad == Pad::Space {
        rest.trim_start_matches(' ')
    } else {
        rest
    };
    let digits = rest
        .bytes()
        .take(width)
        .take_while(u8::is_ascii_digit)
        .count();
    let enough = match pad {
        Pad::Zero => digits == width,
        Pad::None | Pad::Space => digits >= 1,
    };
    if !enough {
        return None;
    }
    Some((rest[..digits].parse().ok()?, &rest[digits..]))
}

fn read_name<'v>(rest: &'v str, names: &[&str], abbreviated: bool) -> Option<(usize, &'v str)> {
    names.iter().enumerate().find_map(|(index, name)| {
        let name = if abbreviated { &name[..3] } else { name };
        let head = rest.get(..name.len())?;
        head.eq_ignore_ascii_case(name)
            .then(|| (index, &rest[name.len()..]))
    })
}

/// A date with no `date-format`: `YYYY-MM-DD`, `YYYY/MM/DD` or `YYYY.MM.DD`,
/// with one- or two-digit month and day.
#[must_use]
pub fn parse_default(value: &str) -> Option<(i32, u32, u32)> {
    let value = value.trim();
    let separator = value.chars().find(|c| !c.is_ascii_digit())?;
    if !matches!(separator, '-' | '/' | '.') {
        return None;
    }
    let mut parts = value.split(separator);
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || y.len() != 4
        || !(1..=2).contains(&m.len())
        || !(1..=2).contains(&d.len())
        || ![y, m, d]
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let date = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    valid(date.0, date.1, date.2).then_some(date)
}

/// `YYYY-MM-DD`.
#[must_use]
pub fn iso((year, month, day): (i32, u32, u32)) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn valid(year: i32, month: u32, day: u32) -> bool {
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn from_ordinal(year: i32, ordinal: u32) -> Option<(i32, u32, u32)> {
    let mut left = ordinal;
    for month in 1..=12 {
        let days = days_in_month(year, month);
        if (1..=days).contains(&left) {
            return Some((year, month, left));
        }
        left = left.checked_sub(days)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(format: &str, value: &str) -> Option<String> {
        DateFormat::compile(format).unwrap().parse(value).map(iso)
    }

    #[test]
    fn default_formats() {
        assert_eq!(
            parse_default("2020-1-5").map(iso).as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(
            parse_default("2020/01/05").map(iso).as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(
            parse_default("2020.01.05").map(iso).as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(parse_default("2020-01-05 10:00"), None);
        assert_eq!(parse_default("20200105"), None);
        assert_eq!(parse_default("2020-01/05"), None);
        assert_eq!(parse_default("2020-02-30"), None);
    }

    #[test]
    fn padding_follows_the_directive() {
        assert_eq!(parse("%m/%d/%Y", "1/5/2020"), None);
        assert_eq!(
            parse("%-m/%-d/%Y", "1/5/2020").as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(parse("%Y-%m-%d", "2020-1-5"), None);
        assert_eq!(parse("%Y%m%d", "20200105").as_deref(), Some("2020-01-05"));
        assert_eq!(
            parse("%e.%m.%Y", "5.01.2020").as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(
            parse("%d/%Y/%m", "10/2009/09").as_deref(),
            Some("2009-09-10")
        );
    }

    #[test]
    fn names_years_times_and_ordinals() {
        assert_eq!(
            parse("%d %b %Y", "05 jan 2020").as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(parse("%d %b %Y", "05 January 2020"), None);
        assert_eq!(parse("%d %B %Y", "05 Jan 2020"), None);
        assert_eq!(
            parse("%d-%b-%y", "05-Jan-20").as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(
            parse("%d-%b-%y", "05-Jan-69").as_deref(),
            Some("1969-01-05")
        );
        assert_eq!(parse("%m/%d", "01/15").as_deref(), Some("1970-01-15"));
        assert_eq!(
            parse("%m/%d/%Y %l:%M %p", "01/05/2020  9:30 PM").as_deref(),
            Some("2020-01-05")
        );
        assert_eq!(parse("%m/%d/%Y", "01/05/2020x"), None);
        assert_eq!(parse("%m/%d/%y", "01/05/2020"), None);
        assert_eq!(parse("%Y-%j", "2020-032").as_deref(), Some("2020-02-01"));
    }

    #[test]
    fn zones_are_refused() {
        assert!(DateFormat::compile("%Y-%m-%dT%H:%M:%S%z").is_err());
        assert!(DateFormat::compile("%Y %Z").is_err());
    }
}
