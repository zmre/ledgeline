//! How reconciling says a day, an account and an amount to a person.

use crate::decimal::Dec;
use crate::display::format_amount;
use crate::edit_wire::infer_style;
use crate::model::{AmountStyle, Commodity, Journal};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `2026-03-31` as `March 31` in the year of `today`, and as `March 31, 2026`
/// in any other; anything else as it is.
#[must_use]
pub fn day(iso: &str, today: &str) -> String {
    parts(iso).map_or_else(
        || iso.to_string(),
        |(year, month, day)| {
            if today.split('-').next() == Some(year) {
                format!("{month} {day}")
            } else {
                format!("{month} {day}, {year}")
            }
        },
    )
}

/// `2026-03-31` as `Mar 31, 2026`; anything else as it is.
#[must_use]
pub fn date(iso: &str) -> String {
    parts(iso).map_or_else(
        || iso.to_string(),
        |(year, month, day)| format!("{} {day}, {year}", &month[..3]),
    )
}

fn parts(iso: &str) -> Option<(&str, &'static str, u8)> {
    let mut parts = iso.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
    Some((year, month, day.parse().ok()?))
}

/// The last part of an account's name: `checking` for `assets:bank:checking`.
#[must_use]
pub fn name(account: &str) -> &str {
    account.rsplit(':').next().unwrap_or(account)
}

/// Says amounts of one commodity in the journal's own style.
#[derive(Debug, Clone)]
pub struct Money {
    commodity: Commodity,
    style: AmountStyle,
}

impl Money {
    #[must_use]
    pub fn of(journal: &Journal, commodity: &Commodity) -> Self {
        Self {
            commodity: commodity.clone(),
            style: infer_style(journal, commodity, 0),
        }
    }

    /// `quantity` with at least the commodity's usual digits, and never fewer
    /// than it has.
    #[must_use]
    pub fn show(&self, quantity: Dec) -> String {
        let places = self.style.precision.max(quantity.normalized().places);
        let mut style = self.style.clone();
        style.precision = places;
        format_amount(&self.commodity.0, quantity, &style, places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_amounts_read_as_people_write_them() {
        assert_eq!(day("2026-03-31", "2026-12-30"), "March 31");
        assert_eq!(day("2026-03-31", "2027-01-02"), "March 31, 2026");
        assert_eq!(day("2001-03-31", "2026-12-30"), "March 31, 2001");
        assert_eq!(date("2026-03-01"), "Mar 1, 2026");
        assert_eq!(day("soon", "2026-12-30"), "soon");
        assert_eq!(date("2026-13-01"), "2026-13-01");
        let journal = crate::parse_journal("commodity $1,000.00\n", "t.journal").expect("parses");
        let money = Money::of(&journal, &Commodity("$".into()));
        assert_eq!(money.show(Dec::new(5, 0)), "$5.00");
        assert_eq!(money.show(Dec::new(-12_345_675, 3)), "$-12,345.675");
    }
}
