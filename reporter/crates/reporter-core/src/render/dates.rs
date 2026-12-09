//! Civil dates as day numbers, for calendars, streaks and pace. Pure
//! arithmetic (Howard Hinnant's `days_from_civil`), so the renderer needs no
//! date crate and stays iOS-safe.

/// A day: the count of days since 1970-01-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub i64);

impl Day {
    /// From year, month (1–12) and day (1–31). No validation beyond what
    /// [`Day::parse`] does.
    #[must_use]
    pub fn from_ymd(year: i64, month: u32, day: u32) -> Self {
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Self(era * 146_097 + doe - 719_468)
    }

    /// An ISO `YYYY-MM-DD` date (the first ten characters are read, so a
    /// timestamp works too). `None` when it isn't a real date.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.get(..10)?;
        let mut parts = text.split('-');
        let year: i64 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !(1..=12).contains(&month) {
            return None;
        }
        (day >= 1 && day <= days_in_month(year, month)).then(|| Self::from_ymd(year, month, day))
    }

    /// `(year, month, day)`.
    #[must_use]
    pub fn ymd(self) -> (i64, u32, u32) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        // Both are in range by construction (1–31, 1–12).
        (
            year,
            u32::try_from(month).unwrap_or(1),
            u32::try_from(day).unwrap_or(1),
        )
    }

    /// ISO `YYYY-MM-DD`.
    #[must_use]
    pub fn iso(self) -> String {
        let (y, m, d) = self.ymd();
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// 0 = Monday … 6 = Sunday.
    #[must_use]
    pub fn weekday(self) -> u32 {
        // 1970-01-01 was a Thursday (3).
        u32::try_from((self.0 + 3).rem_euclid(7)).unwrap_or(0)
    }

    /// `n` days later (earlier when negative).
    #[must_use]
    pub fn plus(self, n: i64) -> Self {
        Self(self.0 + n)
    }

    /// The first day of the next month.
    #[must_use]
    pub fn next_month(self) -> Self {
        let (y, m, _) = self.ymd();
        if m == 12 {
            Self::from_ymd(y + 1, 1, 1)
        } else {
            Self::from_ymd(y, m + 1, 1)
        }
    }

    /// The same day a year earlier (29 Feb → 28 Feb).
    #[must_use]
    pub fn year_before(self) -> Self {
        let (y, m, d) = self.ymd();
        Self::from_ymd(y - 1, m, d.min(days_in_month(y - 1, m)))
    }
}

/// Days in `month` of `year`.
#[must_use]
pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// English short month names, for axis labels.
pub const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// English short weekday names, Monday first.
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// A month's short name (`Sep`).
#[must_use]
pub fn month_name(month: u32) -> &'static str {
    MONTHS[usize::try_from(month.clamp(1, 12) - 1).unwrap_or(0)]
}

/// A period for people: `Nov 2026` (a calendar month), `2026` (a year),
/// `2026-11-29` (a day), else `2026-10-31 to 2026-11-29`; `since …` or
/// `until …` when open at one end. `end` is the day after the last. A
/// period still under way on `today` stops there: `Dec 2026 so far`,
/// `2026-12-07 to today`, `today`. None when neither end is known: all
/// time, which needs no saying.
#[must_use]
pub fn period_text(start: Option<Day>, end: Option<Day>, today: Option<Day>) -> Option<String> {
    let last = end.map(|e| e.plus(-1));
    // Under way: today is inside it, so its last day hasn't come yet.
    let open = matches!((start, last, today), (Some(s), Some(l), Some(t)) if s <= t && t < l);
    match (start, last) {
        (None, None) => None,
        (Some(s), None) => Some(format!("since {}", s.iso())),
        (None, Some(l)) => Some(format!("until {}", l.iso())),
        (Some(s), Some(l)) => {
            let (sy, sm, sd) = s.ymd();
            let (ly, lm, ld) = l.ymd();
            let so_far = if open { " so far" } else { "" };
            Some(if s == l {
                s.iso()
            } else if sd == 1 && end == Some(s.next_month()) {
                format!("{} {sy}{so_far}", month_name(sm))
            } else if (sm, sd, lm, ld) == (1, 1, 12, 31) && sy == ly {
                format!("{sy}{so_far}")
            } else if open && today == Some(s) {
                "today".to_string()
            } else if open {
                format!("{} to today", s.iso())
            } else {
                format!("{} to {}", s.iso(), l.iso())
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_weekdays() {
        for iso in [
            "1970-01-01",
            "2000-02-29",
            "2026-11-30",
            "2026-12-07",
            "1999-12-31",
        ] {
            assert_eq!(Day::parse(iso).unwrap().iso(), iso);
        }
        assert_eq!(Day::parse("1970-01-01").unwrap().0, 0);
        // 2026-12-07 is a Monday.
        assert_eq!(Day::parse("2026-12-07").unwrap().weekday(), 0);
        assert_eq!(Day::parse("2026-12-06").unwrap().weekday(), 6);
        assert_eq!(Day::parse("2026-02-30"), None);
        assert_eq!(Day::parse("2026-13-01"), None);
        assert_eq!(Day::parse("2026-1"), None);
        assert_eq!(
            Day::parse("2026-12-15").unwrap().next_month().iso(),
            "2027-01-01"
        );
        assert_eq!(
            Day::parse("2028-02-29").unwrap().year_before().iso(),
            "2027-02-28"
        );
    }
}
