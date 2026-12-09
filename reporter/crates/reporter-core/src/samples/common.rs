//! What every sample generator shares: a seeded random source keyed by the
//! calendar day, day arithmetic, and amount formatting.
//!
//! **Deterministic, and stable as the days pass.** Every random draw comes
//! from [`Rng::day`], seeded by the generator's salt and the day's number.
//! So the samples written as of one date are always the same bytes, and the
//! samples written a day later hold the same history plus one more day: only
//! the window (how far back from today they start) moves.

use std::fmt::Write as _;

use ledgeline_core::reports::periods::{days_from_iso, iso_from_days};

/// A small deterministic random source (`SplitMix64`). Not for anything but
/// invented sample data.
pub(crate) struct Rng(u64);

impl Rng {
    /// The source for one generator (`salt`) on one day (`day`, days after
    /// 1970-01-01).
    pub(crate) fn day(salt: u64, day: i64) -> Self {
        // The day's bits are mixed in, so neighbouring days differ in every bit.
        let mut rng = Self(salt ^ (day as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        rng.next();
        rng
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A whole number in `lo..=hi`.
    pub(crate) fn range(&mut self, lo: i64, hi: i64) -> i64 {
        debug_assert!(lo <= hi);
        let span = (hi - lo + 1) as u64;
        lo + (self.next() % span) as i64
    }

    /// True `percent` times in a hundred.
    pub(crate) fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    /// One of `items` (not empty).
    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
}

/// A calendar day, as days after 1970-01-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Day(pub(crate) i64);

impl Day {
    /// `today`, which the caller has checked is an ISO date.
    pub(crate) fn of(iso: &str) -> Self {
        Self(days_from_iso(iso))
    }

    /// `n` days earlier.
    pub(crate) fn minus(self, n: i64) -> Self {
        Self(self.0 - n)
    }

    /// `n` days later.
    pub(crate) fn plus(self, n: i64) -> Self {
        Self(self.0 + n)
    }

    /// `YYYY-MM-DD`.
    pub(crate) fn iso(self) -> String {
        iso_from_days(self.0)
    }

    /// 0 for Sunday … 6 for Saturday (1970-01-01 was a Thursday).
    pub(crate) fn weekday(self) -> i64 {
        (self.0 + 4).rem_euclid(7)
    }

    /// Monday to Friday.
    pub(crate) fn is_weekday(self) -> bool {
        (1..=5).contains(&self.weekday())
    }

    /// The day of the month.
    pub(crate) fn day_of_month(self) -> u32 {
        self.iso()[8..].parse().unwrap_or(1)
    }

    /// `YYYY-MM`.
    pub(crate) fn month(self) -> String {
        self.iso()[..7].to_string()
    }

    /// Every day from `self` to `last`, both included.
    pub(crate) fn through(self, last: Self) -> impl Iterator<Item = Self> {
        (self.0..=last.0).map(Self)
    }
}

/// Dollars with digit groups, as the sample books write them: `$1,234.50`,
/// `$-75.00`.
pub(crate) fn usd(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("${sign}{grouped}.{:02}", cents % 100)
}

/// One decimal place: `181.4`.
pub(crate) fn tenths(tenths: i64) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let t = tenths.unsigned_abs();
    format!("{sign}{}.{}", t / 10, t % 10)
}

/// A transaction's postings, the accounts padded to one column.
pub(crate) fn postings(out: &mut String, rows: &[(String, String)]) {
    let width = rows.iter().map(|(a, _)| a.len()).max().unwrap_or(0);
    for (account, amount) in rows {
        if amount.is_empty() {
            let _ = writeln!(out, "    {account}");
        } else {
            let _ = writeln!(out, "    {account:<width$}  {amount}");
        }
    }
}

/// The header every generated file starts with.
pub(crate) fn header(what: &str, today: &str) -> String {
    format!(
        "; {what}\n\
         ; Invented sample data for Ledgeline Reporter (plan 57 §12): no real\n\
         ; people, accounts or numbers. Written by reporter_core::samples as of\n\
         ; {today}; `just reporter-samples` rewrites the checked-in copy.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dollars_group_digits_and_keep_the_sign() {
        assert_eq!(usd(0), "$0.00");
        assert_eq!(usd(123_456), "$1,234.56");
        assert_eq!(usd(-7_500), "$-75.00");
        assert_eq!(usd(100_000_000), "$1,000,000.00");
    }

    #[test]
    fn days_know_their_weekday() {
        assert_eq!(Day::of("2026-12-08").weekday(), 2, "a Tuesday");
        assert_eq!(Day::of("2026-12-06").weekday(), 0, "a Sunday");
        assert_eq!(Day::of("2026-12-08").minus(8).iso(), "2026-11-30");
    }

    #[test]
    fn the_same_day_draws_the_same_numbers() {
        let a: Vec<u64> = (0..5).map(|_| Rng::day(7, 20_000).next()).collect();
        let mut r = Rng::day(7, 20_000);
        let first = r.next();
        assert_eq!(a[0], first);
        assert_ne!(Rng::day(7, 20_001).next(), first);
    }
}
