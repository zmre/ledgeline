//! What a running timer's figure counts (`time.running-shows`), wherever it
//! shows: the Invoicer's lamp, timer button and window title, and Ledgeline
//! Timer's menu bar. One rule, so the menu bar and the Invoicer always agree
//! (the web app computes the same in TypeScript):
//!
//! - `session`: the running stretch's whole minutes, the ones reached (never
//!   rounded up: the figure turns over as each minute is reached);
//! - `account` (the default): the running account's banked time today in
//!   the rounded minutes its slot shows, plus the stretch's whole minutes, so
//!   stopping or switching away and coming back picks up where it left off
//!   (whether or not a slot holds the account);
//! - `day`: everything banked today in rounded minutes, plus the stretch's
//!   whole minutes (all of it, a stretch begun before midnight too).
//!
//! Banked time is rounded once, on its sum: half a minute and up rounds up,
//! never below zero ([`banked_minutes`]).
//!
//! Written as a running timer reads ([`minutes_text`]): `0m` in its first
//! minute, `12m`, `1h 22m`, never seconds.

use super::track::TrackState;
use serde_json::Value;

/// What a running timer's figure counts. See the [module docs](self).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RunningShows {
    /// The running account's time today.
    #[default]
    Account,
    /// Everything tracked today.
    Day,
    /// Only this stretch.
    Session,
}

impl RunningShows {
    /// The preference's value: `account`, `day`, `session`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Day => "day",
            Self::Session => "session",
        }
    }

    /// The value named `text`, if it is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "account" => Some(Self::Account),
            "day" => Some(Self::Day),
            "session" => Some(Self::Session),
            _ => None,
        }
    }

    /// From the effective preferences' wire object
    /// (`{"time": {"running-shows": …}}`); the default when absent.
    #[must_use]
    pub fn from_prefs(prefs: &Value) -> Self {
        prefs["time"]["running-shows"]
            .as_str()
            .and_then(Self::parse)
            .unwrap_or_default()
    }
}

/// Banked seconds in the whole minutes the slots show them in: half a
/// minute and up rounds up, never below zero. Rounded once, on the sum.
#[must_use]
pub fn banked_minutes(seconds: i64) -> i64 {
    (seconds.max(0) + 30) / 60
}

/// A running stretch's whole minutes: the ones reached, never negative.
#[must_use]
pub fn whole_minutes(seconds: i64) -> i64 {
    seconds.max(0) / 60
}

/// Minutes as a running timer reads: `0m`, `12m`, `1h 05m`, `1h 22m` (the
/// web's `elapsedText`).
#[must_use]
pub fn minutes_text(minutes: i64) -> String {
    let minutes = minutes.max(0);
    let (hours, rest) = (minutes / 60, minutes % 60);
    if hours > 0 {
        format!("{hours}h {rest:02}m")
    } else {
        format!("{rest}m")
    }
}

/// A running timer's three figures, in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Figures {
    /// The stretch's whole minutes.
    pub session: i64,
    /// The running account's banked minutes today plus the stretch's.
    pub account: i64,
    /// Every banked minute today plus the stretch's.
    pub day: i64,
}

impl Figures {
    /// From the running account's banked seconds today, everything banked
    /// today, and the running stretch's seconds.
    #[must_use]
    pub fn of(account_banked: i64, day_banked: i64, session_seconds: i64) -> Self {
        let session = whole_minutes(session_seconds);
        Self {
            session,
            account: banked_minutes(account_banked) + session,
            day: banked_minutes(day_banked) + session,
        }
    }

    /// `state`'s running timer, its stretch `session_seconds` long (the
    /// caller's clock, live), or `None` when nothing runs.
    #[must_use]
    pub fn running(state: &TrackState, session_seconds: i64) -> Option<Self> {
        state.running.as_ref().map(|running| {
            Self::of(
                running.banked_today.seconds,
                state.banked_today.seconds,
                session_seconds,
            )
        })
    }

    /// The figure `shows` counts.
    #[must_use]
    pub const fn shown(self, shows: RunningShows) -> i64 {
        match shows {
            RunningShows::Account => self.account,
            RunningShows::Day => self.day,
            RunningShows::Session => self.session,
        }
    }
}

/// What a timer that just stopped came to, as `shows` counts it, from
/// banked seconds today: `session`, what the stop banked on its account
/// (`account_after` less `account_before`, in rounded minutes); `account`,
/// the account's total after it; `day`, the day's total after it.
#[must_use]
pub fn stopped_minutes(
    shows: RunningShows,
    account_before: i64,
    account_after: i64,
    day_after: i64,
) -> i64 {
    match shows {
        RunningShows::Session => {
            (banked_minutes(account_after) - banked_minutes(account_before)).max(0)
        }
        RunningShows::Account => banked_minutes(account_after),
        RunningShows::Day => banked_minutes(day_after),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The web app's table, the same cases and the same text (its `null`,
    /// no slot holding the running account, is 0 banked here: the running
    /// view's `banked_today` counts the account either way).
    /// (shows, account banked s, day banked s, stretch s) → (minutes, text).
    const CASES: &[(RunningShows, i64, i64, i64, i64, &str)] = &[
        (RunningShows::Session, 0, 0, 59, 0, "0m"),
        (RunningShows::Session, 0, 0, 60, 1, "1m"),
        (RunningShows::Session, 1500, 4500, 725, 12, "12m"),
        (RunningShows::Session, 0, 0, 90000, 1500, "25h 00m"),
        (RunningShows::Session, 0, 0, -5, 0, "0m"),
        (RunningShows::Account, 1500, 4500, 59, 25, "25m"),
        (RunningShows::Account, 1500, 4500, 60, 26, "26m"),
        (RunningShows::Account, 89, 89, 0, 1, "1m"),
        (RunningShows::Account, 90, 90, 0, 2, "2m"),
        (RunningShows::Account, 29, 29, 30, 0, "0m"),
        (RunningShows::Account, 3300, 3300, 300, 60, "1h 00m"),
        (RunningShows::Account, 3600, 4500, 300, 65, "1h 05m"),
        (RunningShows::Account, 3600, 4500, 4929, 142, "2h 22m"),
        (RunningShows::Account, 0, 4500, 125, 2, "2m"),
        (RunningShows::Day, 1500, 4500, 0, 75, "1h 15m"),
        (RunningShows::Day, 1500, 4500, 125, 77, "1h 17m"),
        (RunningShows::Day, 1500, 4919, 0, 82, "1h 22m"),
        (RunningShows::Day, 0, 29, 59, 0, "0m"),
        (RunningShows::Day, 0, 36000, 0, 600, "10h 00m"),
        (RunningShows::Day, 0, 0, 4929, 82, "1h 22m"),
    ];

    #[test]
    fn running_shows_counts_as_the_web_does() {
        for &(shows, account, day, session, minutes, text) in CASES {
            let shown = Figures::of(account, day, session).shown(shows);
            assert_eq!(
                (shown, minutes_text(shown).as_str()),
                (minutes, text),
                "{shows:?} account {account}s day {day}s stretch {session}s"
            );
        }
    }

    #[test]
    fn minutes_round_and_read_as_the_web_does() {
        assert_eq!(
            [-90, -30, 0, 29, 30, 89, 90, 4919].map(banked_minutes),
            [0, 0, 0, 0, 1, 1, 2, 82]
        );
        assert_eq!([-1, 0, 59, 60, 119].map(whole_minutes), [0, 0, 0, 1, 1]);
        assert_eq!(
            [0, 12, 59, 60, 65, 82, 600, 1500].map(minutes_text),
            [
                "0m", "12m", "59m", "1h 00m", "1h 05m", "1h 22m", "10h 00m", "25h 00m"
            ]
        );
    }

    #[test]
    fn a_stop_comes_to_what_the_figure_counts() {
        // 1h banked, then a 12m45s stretch banked as 13m; 1h 15m in the day.
        let (before, after, day) = (3600, 3600 + 13 * 60, 4500 + 13 * 60);
        assert_eq!(
            stopped_minutes(RunningShows::Session, before, after, day),
            13
        );
        assert_eq!(
            stopped_minutes(RunningShows::Account, before, after, day),
            73
        );
        assert_eq!(stopped_minutes(RunningShows::Day, before, after, day), 88);
        // A discard banks nothing.
        assert_eq!(
            stopped_minutes(RunningShows::Session, before, before, day),
            0
        );
    }

    #[test]
    fn the_preference_reads_with_its_default() {
        let prefs = |value: Value| serde_json::json!({ "time": { "running-shows": value } });
        assert_eq!(
            RunningShows::from_prefs(&prefs("day".into())),
            RunningShows::Day
        );
        assert_eq!(
            RunningShows::from_prefs(&prefs("session".into())),
            RunningShows::Session
        );
        assert_eq!(
            RunningShows::from_prefs(&prefs("bogus".into())),
            RunningShows::Account
        );
        assert_eq!(
            RunningShows::from_prefs(&Value::Null),
            RunningShows::Account
        );
        for shows in [
            RunningShows::Account,
            RunningShows::Day,
            RunningShows::Session,
        ] {
            assert_eq!(RunningShows::parse(shows.name()), Some(shows));
        }
    }
}
