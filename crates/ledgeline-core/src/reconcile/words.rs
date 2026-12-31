//! How reconciling says a day, an account and an amount to a person.

use crate::decimal::Dec;
use crate::edit::render_amount;
use crate::edit_wire::infer_style;
use crate::model::{Amount, AmountStyle, Commodity, Journal};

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

/// `2026-03-31` as `March 31`; anything else as it is.
#[must_use]
pub fn day(iso: &str) -> String {
    parts(iso).map_or_else(
        || iso.to_string(),
        |(_, month, day)| format!("{month} {day}"),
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

/// Writes amounts of one commodity as the journal does.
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
        render_amount(&Amount {
            commodity: self.commodity.clone(),
            commodity_as_written: None,
            quantity: quantity.rounded(places).unwrap_or(quantity),
            style,
            cost: None,
            lot: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_amounts_read_as_people_write_them() {
        assert_eq!(day("2026-03-31"), "March 31");
        assert_eq!(date("2026-03-01"), "Mar 1, 2026");
        assert_eq!(day("soon"), "soon");
        assert_eq!(date("2026-13-01"), "2026-13-01");
        let journal = crate::parse_journal("commodity $1,000.00\n", "t.journal").expect("parses");
        let money = Money::of(&journal, &Commodity("$".into()));
        assert_eq!(money.show(Dec::new(5, 0)), "$5.00");
        assert_eq!(money.show(Dec::new(-12_345_675, 3)), "$-12,345.675");
    }
}
