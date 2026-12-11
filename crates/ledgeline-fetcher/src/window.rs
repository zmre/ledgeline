//! Date windows: split `[since, until]` into fixed-size pieces, and halve a
//! piece when the API says it holds more results than it will return (GitHub
//! search stops at 1,000, HubSpot at 10,000).
//!
//! Pure functions; the engine decides when to call them.

use chrono::{Days, NaiveDate};

/// An inclusive date range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateWindow {
    pub start: NaiveDate,
    pub end: NaiveDate,
}

impl DateWindow {
    /// `None` when `end` is before `start`.
    #[must_use]
    pub fn new(start: NaiveDate, end: NaiveDate) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    /// Days covered, counting both ends.
    #[must_use]
    pub fn days(&self) -> u64 {
        // `end >= start` by construction, so this is never negative.
        u64::try_from((self.end - self.start).num_days()).unwrap_or(0) + 1
    }

    /// Two halves with no gap or overlap, or `None` for a one-day window.
    #[must_use]
    pub fn halve(&self) -> Option<(Self, Self)> {
        let first_len = self.days() / 2;
        if first_len == 0 {
            return None;
        }
        let first_end = self.start.checked_add_days(Days::new(first_len - 1))?;
        Self::new(self.start, first_end).zip(Self::new(first_end.succ_opt()?, self.end))
    }
}

/// Split `[since, until]` into windows of `days` days. The last one may be
/// shorter. `days == 0` means one window for the whole range; `since` after
/// `until` gives none.
#[must_use]
pub fn split(since: NaiveDate, until: NaiveDate, days: u32) -> Vec<DateWindow> {
    let step = u64::from(days.max(1));
    let whole = DateWindow::new(since, until);
    if days == 0 {
        return whole.into_iter().collect();
    }
    std::iter::successors(whole.map(|w| w.start), |start| {
        start
            .checked_add_days(Days::new(step))
            .filter(|next| *next <= until)
    })
    .filter_map(|start| {
        let end = start
            .checked_add_days(Days::new(step - 1))
            .map_or(until, |e| e.min(until));
        DateWindow::new(start, end)
    })
    .collect()
}

/// What the API reported about a window's result set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResultCount {
    /// The total the API says matched (`total_count`, `total`).
    pub total: Option<u64>,
    /// The API admits it returned a partial set (GitHub's
    /// `incomplete_results`).
    pub incomplete: bool,
}

/// What to do with a window after its first page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refine {
    /// Within the cap: page through it.
    Keep,
    /// Too many: fetch these two instead.
    Split(DateWindow, DateWindow),
    /// Already one day and still too many. Fetch what the API returns and
    /// tell the user some records may be missing.
    OverCapOneDay { warning: String },
}

/// Decide whether `window` must be split, given the API's `cap` on results
/// per query (`None` = no cap known, only `incomplete` counts).
#[must_use]
pub fn refine(window: DateWindow, count: ResultCount, cap: Option<u64>) -> Refine {
    let over = count.incomplete || matches!((count.total, cap), (Some(t), Some(c)) if t > c);
    if !over {
        return Refine::Keep;
    }
    window.halve().map_or_else(
        || Refine::OverCapOneDay {
            warning: format!(
                "{}: the API reports {} results for one day{}; some may be missing",
                window.start,
                count
                    .total
                    .map_or_else(|| "incomplete".to_string(), |t| t.to_string()),
                cap.map_or_else(String::new, |c| format!(", more than its limit of {c}")),
            ),
        },
        |(a, b)| Refine::Split(a, b),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date")
    }

    fn w(a: &str, b: &str) -> DateWindow {
        DateWindow::new(d(a), d(b)).expect("window")
    }

    #[test]
    fn splits_without_gaps_or_overlap() {
        let ws = split(d("2026-01-01"), d("2026-03-05"), 30);
        assert_eq!(
            ws,
            vec![
                w("2026-01-01", "2026-01-30"),
                w("2026-01-31", "2026-03-01"),
                w("2026-03-02", "2026-03-05"),
            ]
        );
        ws.windows(2)
            .for_each(|p| assert_eq!(p[0].end.succ_opt(), Some(p[1].start)));
    }

    #[test]
    fn edge_ranges() {
        assert_eq!(
            split(d("2026-01-01"), d("2026-01-01"), 7),
            vec![w("2026-01-01", "2026-01-01")]
        );
        assert_eq!(split(d("2026-01-02"), d("2026-01-01"), 7), vec![]);
        assert_eq!(
            split(d("2026-01-01"), d("2026-12-31"), 0),
            vec![w("2026-01-01", "2026-12-31")]
        );
        assert_eq!(
            split(d("2026-01-01"), d("2026-01-14"), 7),
            vec![w("2026-01-01", "2026-01-07"), w("2026-01-08", "2026-01-14")]
        );
        assert_eq!(split(d("2026-01-01"), d("2026-01-03"), 1).len(), 3);
    }

    #[test]
    fn halves() {
        assert_eq!(
            w("2026-01-01", "2026-01-10").halve(),
            Some((w("2026-01-01", "2026-01-05"), w("2026-01-06", "2026-01-10")))
        );
        assert_eq!(
            w("2026-01-01", "2026-01-03").halve(),
            Some((w("2026-01-01", "2026-01-01"), w("2026-01-02", "2026-01-03")))
        );
        assert_eq!(
            w("2026-01-01", "2026-01-02").halve(),
            Some((w("2026-01-01", "2026-01-01"), w("2026-01-02", "2026-01-02")))
        );
        assert_eq!(w("2026-01-01", "2026-01-01").halve(), None);
    }

    #[test]
    fn refines_on_cap_and_incomplete() {
        let win = w("2026-01-01", "2026-01-04");
        let under = ResultCount {
            total: Some(1000),
            incomplete: false,
        };
        let over = ResultCount {
            total: Some(1001),
            incomplete: false,
        };
        assert_eq!(refine(win, under, Some(1000)), Refine::Keep);
        assert_eq!(refine(win, over, None), Refine::Keep);
        assert_eq!(
            refine(win, over, Some(1000)),
            Refine::Split(w("2026-01-01", "2026-01-02"), w("2026-01-03", "2026-01-04"))
        );
        let partial = ResultCount {
            total: None,
            incomplete: true,
        };
        assert!(matches!(refine(win, partial, None), Refine::Split(..)));
        let one = w("2026-01-01", "2026-01-01");
        match refine(one, over, Some(1000)) {
            Refine::OverCapOneDay { warning } => {
                assert!(warning.contains("2026-01-01") && warning.contains("1001"));
            }
            other => panic!("expected a warning, got {other:?}"),
        }
    }
}
