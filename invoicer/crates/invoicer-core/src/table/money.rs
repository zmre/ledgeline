//! Money, percentages and quantities as the bill table writes them, in the
//! journal's own commodity style. All arithmetic is `ledgeline_core`'s exact
//! [`Dec`]; rounding is to the commodity's precision, half away from zero.

use ledgeline_core::Dec;
use ledgeline_core::decimal::DecError;
use ledgeline_core::display::format_amount;
use ledgeline_core::model::{AmountStyle, Commodity, CommoditySide, DigitGroups, Journal};
use ledgeline_core::parse::JournalStyles;
use std::sync::Arc;
use thiserror::Error;

/// Why a cell isn't the number it should be.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NumberError {
    /// Not an amount in the invoice's commodity.
    #[error("`{text}` is not an amount in {commodity}")]
    NotMoney {
        /// The cell text.
        text: String,
        /// The invoice's commodity.
        commodity: String,
    },
    /// Not a number.
    #[error("`{0}` is not a number")]
    NotNumber(String),
    /// Not a percentage.
    #[error("`{0}` is not a percentage")]
    NotPercent(String),
    /// Too large to compute with.
    #[error("the amounts are too large")]
    Overflow,
    /// A number whose separators could mean two values: `0.83` in a table
    /// whose decimal mark is `,` is 0,83 written the other way or 83.
    #[error("{}", ambiguous_message(.text, *.mark, .suggestion.as_deref()))]
    Ambiguous {
        /// The cell text.
        text: String,
        /// The table's decimal mark.
        mark: char,
        /// The number with `.` and `,` swapped, when that reads cleanly.
        suggestion: Option<String>,
    },
}

impl From<DecError> for NumberError {
    fn from(_: DecError) -> Self {
        Self::Overflow
    }
}

fn ambiguous_message(text: &str, mark: char, suggestion: Option<&str>) -> String {
    let head = format!("`{text}` is ambiguous: this invoice's decimal mark is `{mark}`");
    match suggestion {
        Some(fixed) => format!("{head}; did you mean `{fixed}`?"),
        None => format!("{head}, and other separators may only group thousands in threes"),
    }
}

/// Read `number` with [`Dec::parse_strict`], turning an ambiguous literal
/// into [`NumberError::Ambiguous`] for the whole cell `text` and anything
/// else into `other()`.
fn strict(
    number: &str,
    mark: char,
    text: &str,
    other: impl FnOnce() -> NumberError,
) -> Result<Dec, NumberError> {
    match Dec::parse_strict(number, mark) {
        Ok(value) => Ok(value),
        Err(DecError::AmbiguousNumber { .. }) => {
            let swapped: String = number
                .chars()
                .map(|c| match c {
                    '.' => ',',
                    ',' => '.',
                    other => other,
                })
                .collect();
            let suggestion = Dec::parse_strict(&swapped, mark).is_ok().then_some(swapped);
            Err(NumberError::Ambiguous {
                text: text.trim().to_string(),
                mark,
                suggestion,
            })
        }
        Err(_) => Err(other()),
    }
}

/// The invoice's commodity and how the journal writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoneyStyle {
    commodity: Commodity,
    style: AmountStyle,
}

/// A parsed money cell: the value, and whether a sign was written (`-$800`,
/// `$-800`, `+$50`), which is what makes a bare amount row a fixed
/// adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenMoney {
    /// The value.
    pub value: Dec,
    /// A `-` or `+` was written.
    pub signed: bool,
}

impl MoneyStyle {
    /// `commodity` in `style`.
    #[must_use]
    pub fn new(commodity: &str, style: AmountStyle) -> Self {
        Self {
            commodity: Commodity(commodity.to_string()),
            style,
        }
    }

    /// `commodity` as the journal declares it (`commodity $1,000.00`), or
    /// [`MoneyStyle::fallback`] when it declares no style for it.
    #[must_use]
    pub fn from_styles(styles: &JournalStyles<'_>, commodity: &str) -> Self {
        let key = Commodity(commodity.to_string());
        styles.declared_style(&key).map_or_else(
            || Self::fallback(commodity),
            |style| Self::new(commodity, style.clone()),
        )
    }

    /// [`MoneyStyle::from_styles`] for a loaded journal.
    #[must_use]
    pub fn of_journal(journal: &Journal, commodity: &str) -> Self {
        Self::from_styles(&JournalStyles::of(journal), commodity)
    }

    /// The style used when the journal declares none: symbol on the left,
    /// unspaced, `.` decimal mark, `,` thousands, two places.
    #[must_use]
    pub fn fallback(commodity: &str) -> Self {
        Self::new(
            commodity,
            AmountStyle {
                side: CommoditySide::Left,
                spaced: false,
                decimal_mark: Some('.'),
                digit_groups: Some(Arc::new(DigitGroups {
                    mark: ',',
                    sizes: vec![3],
                })),
                precision: 2,
            },
        )
    }

    /// The commodity symbol.
    #[must_use]
    pub fn commodity(&self) -> &str {
        &self.commodity.0
    }

    /// The display style.
    #[must_use]
    pub fn style(&self) -> &AmountStyle {
        &self.style
    }

    /// Fractional digits every computed amount is rounded to.
    #[must_use]
    pub fn precision(&self) -> u32 {
        self.style.precision
    }

    /// The decimal mark numbers in the table are read with.
    #[must_use]
    pub fn decimal_mark(&self) -> char {
        self.style.decimal_mark.unwrap_or('.')
    }

    /// `value` rounded to the commodity's precision, half away from zero.
    ///
    /// # Errors
    /// [`NumberError::Overflow`].
    pub fn round(&self, value: Dec) -> Result<Dec, NumberError> {
        Ok(value.rounded(self.precision())?)
    }

    /// `value` written as the table writes money: the journal's side,
    /// spacing, marks, grouping and precision, with the sign in front of the
    /// symbol (`-$250.00`), as a reader writes it on an invoice.
    #[must_use]
    pub fn format(&self, value: Dec) -> String {
        let rounded = value.rounded(self.precision()).unwrap_or(value);
        let magnitude = rounded.abs().unwrap_or(rounded);
        let text = format_amount(self.commodity(), magnitude, &self.style, self.precision());
        if rounded.mantissa < 0 {
            format!("-{text}")
        } else {
            text
        }
    }

    /// [`format`](Self::format), with no fractional digits on a whole
    /// amount (`$1,500`, `$1,500.50`): the `paid:` mirror's amounts.
    #[must_use]
    pub fn format_compact(&self, value: Dec) -> String {
        let rounded = value.rounded(self.precision()).unwrap_or(value);
        let whole = rounded.rounded(0).is_ok_and(|w| w == rounded);
        if !whole {
            return self.format(rounded);
        }
        let magnitude = rounded.abs().unwrap_or(rounded);
        let text = format_amount(self.commodity(), magnitude, &self.style, 0);
        if rounded.mantissa < 0 {
            format!("-{text}")
        } else {
            text
        }
    }

    /// Read a money cell. The symbol may be on either side or absent, and
    /// the sign before or after it: `-$800`, `$-800`, `800`, `1.234,56 €`.
    ///
    /// # Errors
    /// [`NumberError::NotMoney`] for anything else, including another
    /// commodity's symbol.
    pub fn parse(&self, text: &str) -> Result<WrittenMoney, NumberError> {
        let not_money = || NumberError::NotMoney {
            text: text.to_string(),
            commodity: self.commodity().to_string(),
        };
        let symbol = self.commodity();
        let strip_symbol = |s: &'_ str| -> String {
            let s = s.trim();
            let s = if symbol.is_empty() {
                s
            } else {
                s.strip_prefix(symbol)
                    .or_else(|| s.strip_suffix(symbol))
                    .unwrap_or(s)
            };
            s.trim().to_string()
        };
        let body = plain(text);
        let (outer_negative, outer_signed, rest) = split_sign(body);
        let rest = strip_symbol(rest);
        let (inner_negative, inner_signed, rest) = split_sign(&rest);
        if outer_signed && inner_signed {
            return Err(not_money());
        }
        let number = strip_symbol(rest);
        if number.is_empty() || number.starts_with(['-', '+']) {
            return Err(not_money());
        }
        let magnitude = strict(&number, self.decimal_mark(), text, not_money)?;
        let value = if outer_negative || inner_negative {
            magnitude.neg()?
        } else {
            magnitude
        };
        Ok(WrittenMoney {
            value,
            signed: outer_signed || inner_signed,
        })
    }
}

/// A leading `-`, `+` or `−` (U+2212): `(negative, signed, rest)`.
fn split_sign(text: &str) -> (bool, bool, &str) {
    let text = text.trim();
    text.strip_prefix(['-', '\u{2212}'])
        .map(|rest| (true, true, rest))
        .or_else(|| text.strip_prefix('+').map(|rest| (false, true, rest)))
        .unwrap_or((false, false, text))
}

/// A cell's text with what doesn't change its meaning removed: surrounding
/// whitespace, `&nbsp;` padding, and bold markers (`**$20.00**`).
#[must_use]
pub fn plain(text: &str) -> &str {
    let text = text.trim();
    let text = strip_nbsp(text);
    unbold(text).map_or(text, |inner| strip_nbsp(inner.trim()))
}

fn strip_nbsp(text: &str) -> &str {
    let mut text = text.trim_matches(|c: char| c.is_whitespace());
    loop {
        let next = text
            .strip_prefix("&nbsp;")
            .or_else(|| text.strip_suffix("&nbsp;"))
            .map(|rest| rest.trim_matches(|c: char| c.is_whitespace()));
        match next {
            Some(rest) => text = rest,
            None => return text,
        }
    }
}

/// `**x**` or `__x__` with non-empty `x`: the inner text.
#[must_use]
pub fn unbold(text: &str) -> Option<&str> {
    ["**", "__"].iter().find_map(|mark| {
        text.strip_prefix(mark)
            .and_then(|rest| rest.strip_suffix(mark))
            .filter(|inner| !inner.trim().is_empty())
    })
}

/// A cell that reads as empty: blank, or only `&nbsp;`.
#[must_use]
pub fn is_blank(text: &str) -> bool {
    strip_nbsp(text.trim()).is_empty()
}

/// A written percentage: `-10` for `-10%`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percent(Dec);

impl Percent {
    /// The percentage as written (`8.25` for `8.25%`).
    #[must_use]
    pub fn value(self) -> Dec {
        self.0
    }

    /// The multiplier (`0.0825` for `8.25%`).
    #[must_use]
    pub fn fraction(self) -> Dec {
        Dec::new(self.0.mantissa, self.0.places + 2)
    }

    /// `None` when `text` has no `%` (it isn't trying to be a percentage);
    /// otherwise the percentage or why it isn't one.
    ///
    /// # Errors
    /// [`NumberError::NotPercent`] for `%` text that isn't a number.
    pub fn parse(text: &str, decimal_mark: char) -> Option<Result<Self, NumberError>> {
        let body = plain(text).strip_suffix('%')?;
        let (negative, _, number) = split_sign(body);
        let not = || NumberError::NotPercent(text.to_string());
        let number = number.trim();
        Some(
            (!number.is_empty() && !number.starts_with(['-', '+']))
                .then_some(number)
                .ok_or_else(not)
                .and_then(|n| strict(n, decimal_mark, text, not))
                .and_then(|n| if negative { Ok(n.neg()?) } else { Ok(n) })
                .map(Self),
        )
    }
}

/// A quantity cell's value: a number, or a duration (`0:50`, `1:02:30`)
/// kept as whole seconds so `qty × rate` is exact. Fifty minutes at $300 an
/// hour is $250.00, where `0.83` would bill $249.00 and `0.8333` $249.99.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantity {
    /// A plain number (`3`, `2.5`, `1.234,5`).
    Number(Dec),
    /// `H:MM` or `H:MM:SS`, as signed seconds.
    Seconds(i128),
}

impl Quantity {
    /// `self × rate`, exact before the caller rounds it to the commodity.
    ///
    /// # Errors
    /// [`NumberError::Overflow`].
    pub fn times(self, rate: Dec) -> Result<Dec, NumberError> {
        match self {
            Self::Number(quantity) => Ok(quantity.mul(rate)?),
            Self::Seconds(seconds) => {
                // A whole-cent hourly rate over whole seconds terminates
                // within 12 places, so this is exact before the money
                // rounding; past that the error is far below a cent.
                let (amount, _) = Dec::new(seconds, 0).mul(rate)?.div(Dec::new(3600, 0), 12)?;
                Ok(amount)
            }
        }
    }
}

/// Read a quantity cell: a plain number, signed or not, in the table's
/// decimal mark ([`Dec::parse_strict`]: `0.5` under a `,` mark is refused,
/// never read as 5), or a duration `H:MM` / `H:MM:SS` (`1:30`, `0:05`).
///
/// # Errors
/// [`NumberError::NotNumber`]; [`NumberError::Ambiguous`].
pub fn parse_quantity(text: &str, decimal_mark: char) -> Result<Quantity, NumberError> {
    let (negative, _, number) = split_sign(plain(text));
    let not = || NumberError::NotNumber(text.to_string());
    if number.is_empty() || number.starts_with(['-', '+']) {
        return Err(not());
    }
    if number.contains(':') {
        let seconds = duration_seconds(number).ok_or_else(not)?;
        return Ok(Quantity::Seconds(if negative { -seconds } else { seconds }));
    }
    let magnitude = strict(number, decimal_mark, text, not)?;
    Ok(Quantity::Number(if negative {
        magnitude.neg()?
    } else {
        magnitude
    }))
}

/// `H:MM` or `H:MM:SS` in seconds: any number of hour digits, then two-digit
/// minutes and seconds below 60.
fn duration_seconds(text: &str) -> Option<i128> {
    let mut parts = text.split(':');
    let hours = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if hours.is_empty()
        || !hours.bytes().all(|b| b.is_ascii_digit())
        || rest.is_empty()
        || rest.len() > 2
    {
        return None;
    }
    let mut seconds: i128 = hours.parse().ok()?;
    for part in [rest.first(), rest.get(1)] {
        let value = match part {
            Some(part) if part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit()) => {
                part.parse::<i128>().ok().filter(|v| *v < 60)?
            }
            Some(_) => return None,
            None => 0,
        };
        seconds = seconds.checked_mul(60)?.checked_add(value)?;
    }
    Some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd() -> MoneyStyle {
        MoneyStyle::fallback("$")
    }

    fn eur() -> MoneyStyle {
        MoneyStyle::new(
            "€",
            AmountStyle {
                side: CommoditySide::Right,
                spaced: true,
                decimal_mark: Some(','),
                digit_groups: Some(Arc::new(DigitGroups {
                    mark: '.',
                    sizes: vec![3],
                })),
                precision: 2,
            },
        )
    }

    #[test]
    fn both_sign_placements_read_the_same() {
        let a = usd().parse("-$800").expect("reads");
        let b = usd().parse("$-800").expect("reads");
        assert_eq!(a, b);
        assert_eq!(a.value, Dec::new(-800, 0));
        assert!(a.signed);
        assert!(!usd().parse("$8,000").expect("reads").signed);
        assert!(usd().parse("+$50").expect("reads").signed);
        assert_eq!(
            usd().parse("**$16,700**").expect("reads").value,
            Dec::new(16_700, 0)
        );
        assert_eq!(
            usd().parse("1,234.5").expect("reads").value,
            Dec::new(12_345, 1)
        );
    }

    #[test]
    fn other_commodities_and_double_signs_are_not_money() {
        for text in ["€800", "-$-800", "$", "abc", "", "$ 8 x"] {
            assert!(usd().parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn formatting_puts_the_sign_before_the_symbol() {
        assert_eq!(usd().format(Dec::new(-25_000, 2)), "-$250.00");
        assert_eq!(usd().format(Dec::new(1_648_221, 2)), "$16,482.21");
        assert_eq!(eur().format(Dec::new(-123_456, 2)), "-1.234,56 €");
        assert_eq!(
            eur().parse("1.234,56 €").expect("reads").value,
            Dec::new(123_456, 2)
        );
    }

    #[test]
    fn percentages() {
        let p = Percent::parse("-10%", '.').expect("is one").expect("reads");
        assert_eq!(p.fraction(), Dec::new(-1, 1));
        let p = Percent::parse("8.25%", '.')
            .expect("is one")
            .expect("reads");
        assert_eq!(p.fraction(), Dec::new(825, 4));
        assert!(Percent::parse("$5", '.').is_none());
        assert!(Percent::parse("x%", '.').expect("is one").is_err());
    }

    #[test]
    fn nbsp_and_bold_are_not_content() {
        assert!(is_blank("&nbsp;"));
        assert!(is_blank(" &nbsp; &nbsp; "));
        assert_eq!(plain("**Subtotal**"), "Subtotal");
        assert_eq!(plain("&nbsp;10"), "10");
    }
}
