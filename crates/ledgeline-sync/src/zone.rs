//! `--tz`: the zone a timestamp's calendar date is read in, shared by
//! `--date` and the `date()` column function.

use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, Utc};
use serde_json::Value;

use crate::error::{Error, Result};

/// `--tz`: where a timestamp's calendar date is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zone {
    /// The machine's zone, the default.
    #[default]
    Local,
    Utc,
    Fixed(FixedOffset),
}

impl Zone {
    /// `local` (or none), `utc`, or an offset such as `-07:00`.
    pub fn parse(tz: Option<&str>) -> Result<Zone> {
        match tz {
            None | Some("local") => Ok(Zone::Local),
            Some("utc") => Ok(Zone::Utc),
            Some(offset) => DateTime::parse_from_rfc3339(&format!("2000-01-01T00:00:00{offset}"))
                .map(|d| Zone::Fixed(*d.offset()))
                .map_err(|_| Error::Recipe(format!("--tz={offset}: not an offset"))),
        }
    }

    pub fn date_at(self, at: DateTime<Utc>) -> NaiveDate {
        match self {
            Zone::Local => at.with_timezone(&Local).date_naive(),
            Zone::Utc => at.date_naive(),
            Zone::Fixed(offset) => at.with_timezone(&offset).date_naive(),
        }
    }

    pub fn today(self, now: DateTime<Utc>) -> NaiveDate {
        self.date_at(now)
    }

    /// A record's date: RFC 3339 timestamps are converted to this zone;
    /// plain dates (`2026-12-07`, GA4's `20261207`) and timestamps without
    /// an offset are taken as already local; numbers are unix seconds (or
    /// milliseconds, when too large to be seconds). Anything else, `null`
    /// included, has no date.
    pub fn date_of(self, value: &Value) -> Option<NaiveDate> {
        match value {
            Value::Number(n) => {
                let n = n.as_i64()?;
                let at = if n.abs() >= 100_000_000_000 {
                    DateTime::from_timestamp_millis(n)
                } else {
                    DateTime::from_timestamp(n, 0)
                };
                at.map(|t| self.date_at(t))
            }
            Value::String(s) => {
                let s = s.trim();
                DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|t| self.date_at(t.with_timezone(&Utc)))
                    .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                    .or_else(|| NaiveDate::parse_from_str(s, "%Y%m%d").ok())
                    .or_else(|| {
                        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
                            .ok()
                            .map(|t| t.date())
                    })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn record_dates_follow_the_zone() {
        let west = Zone::parse(Some("-07:00")).unwrap();
        assert_eq!(
            west.date_of(&json!("2026-12-01T03:00:00Z")),
            Some(d("2026-11-30"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!("2026-12-01T03:00:00Z")),
            Some(d("2026-12-01"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!("2026-11-30T23:30:00.000-07:00")),
            Some(d("2026-12-01"))
        );
        assert_eq!(west.date_of(&json!("2026-12-07")), Some(d("2026-12-07")));
        assert_eq!(west.date_of(&json!("20261207")), Some(d("2026-12-07")));
        assert_eq!(
            Zone::Utc.date_of(&json!(1_800_000_000)),
            Some(d("2027-01-15"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!(1_800_000_000_000_i64)),
            Some(d("2027-01-15"))
        );
        assert_eq!(west.date_of(&json!("soon")), None);
        assert_eq!(west.date_of(&json!(null)), None);
        assert!(Zone::parse(Some("nope")).is_err());
    }
}
