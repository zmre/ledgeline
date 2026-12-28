//! Display formatting for amounts — the engine's copy of the SPA's
//! `web/src/lib/domain/money.ts` `displayPlaces` / `formatDec` /
//! `formatAmount`.
//!
//! Search text, check messages and any future non-web UI need to render an
//! amount EXACTLY as the web UI does, so this is a port, not a redesign:
//! `fixtures/display-format/cases.json` — generated from the TypeScript, and
//! asserted by both `web/src/lib/domain/displayFormat.golden.test.ts` and
//! `tests/display_format.rs` — is what keeps the two from drifting.
//!
//! This is a DISPLAY boundary. Exact [`Dec`]s keep their full precision
//! everywhere else; rounding happens here and nowhere upstream.
//!
//! Unlike `edit::render_amount` (which writes journal text and must round-trip
//! through the parser), this renders for people: money is capped at two
//! decimals, and a commodity-less amount carries no symbol.

use crate::decimal::Dec;
use crate::model::{AmountStyle, CommoditySide, DigitGroups};

/// Display cap for MONEY: never more than two decimal places, whatever the
/// style or the value's own precision says. Its unit of account is the cent; a
/// third decimal on a balance is noise.
pub const MAX_DISPLAY_DECIMALS: u32 = 2;

/// Display cap for NON-money quantities (unit/share counts, per-unit rates):
/// 8 places is the finest subdivision in wide use (a satoshi is 1e-8 BTC).
pub const MAX_QUANTITY_DECIMALS: u32 = 8;

/// The decimal mark used when a style names none (`asdecimalmark: null`),
/// exactly as the SPA decodes such a style.
const DEFAULT_DECIMAL_MARK: char = '.';

/// `d` rounded half away from zero to `places`, for display.
///
/// [`Dec::rounded`] can only fail on overflow. Scaling DOWN overflows only when
/// `10^(d.places - places)` exceeds `i128`, i.e. by more than 38 digits — and
/// every `i128` mantissa is then below half the divisor, so the value rounds to
/// zero. Scaling UP past `i128` cannot be represented at all, so the value
/// renders at its own scale instead (no digit is invented or lost).
fn round_display(d: Dec, places: u32) -> Dec {
    d.rounded(places).unwrap_or(if places < d.places {
        Dec::new(0, places)
    } else {
        d
    })
}

/// How many decimal places to render `d` at: `min(precision, max_decimals)`,
/// with one exception.
///
/// Rounding may COMPRESS a number; it must never DELETE one. When the cap would
/// round a non-zero value to zeros — a `$0.00012345` price shown as `0.00` —
/// the places are relaxed to the value's own precision, bounded by
/// [`MAX_QUANTITY_DECIMALS`], but only if that actually reveals a digit (a value
/// below 1e-8 keeps the short zero rather than a row of zeros).
#[must_use]
pub fn display_places(d: Dec, precision: u32, max_decimals: u32) -> u32 {
    let places = precision.min(max_decimals);
    if d.is_zero() || !round_display(d, places).is_zero() {
        return places;
    }
    let relaxed = d.places.min(MAX_QUANTITY_DECIMALS);
    if relaxed > places && !round_display(d, relaxed).is_zero() {
        relaxed
    } else {
        places
    }
}

/// Group integer digits right to left; the last group size repeats (hledger
/// semantics). A zero size stops grouping, as an empty size list does.
pub(crate) fn group_digits(int_digits: &str, groups: &DigitGroups) -> String {
    if groups.sizes.is_empty() {
        return int_digits.to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = int_digits;
    let mut index = 0;
    while !rest.is_empty() {
        let size = usize::from(groups.sizes[index.min(groups.sizes.len() - 1)]);
        if size == 0 || rest.len() <= size {
            parts.push(rest);
            break;
        }
        let (head, tail) = rest.split_at(rest.len() - size);
        parts.push(tail);
        rest = head;
        index += 1;
    }
    parts.reverse();
    parts.join(&groups.mark.to_string())
}

/// Where [`write_dec`] puts a group mark in an integer part of `int_len`
/// digits: bit `i` set means a mark before digit `i` (from the left). The
/// grouping [`group_digits`] does, as positions: the last size repeats and a
/// zero size stops grouping. An `i128` has at most 39 digits, so the integer
/// part always fits the 64 bits.
fn group_marks(int_len: usize, groups: &DigitGroups) -> u64 {
    let Some(last) = groups.sizes.len().checked_sub(1) else {
        return 0;
    };
    let mut marks = 0_u64;
    let mut rest = int_len;
    let mut index = 0;
    while let Some(&size) = groups.sizes.get(index.min(last)) {
        let size = usize::from(size);
        if size == 0 || rest <= size {
            break;
        }
        rest -= size;
        marks |= 1 << rest;
        index += 1;
    }
    marks
}

/// [`format_dec`] appended to `out`, with no allocation of its own: the hot
/// path of a report that renders millions of amounts into one buffer.
pub fn write_dec(out: &mut String, d: Dec, style: &AmountStyle, max_decimals: u32) {
    let rounded = round_display(d, display_places(d, style.precision, max_decimals));
    if rounded.mantissa < 0 {
        out.push('-');
    }
    // The magnitude's digits, most significant first; `u128::MAX` has 39.
    let mut buf = [0_u8; 39];
    let mut rest = rounded.mantissa.unsigned_abs();
    let mut start = buf.len();
    loop {
        start -= 1;
        buf[start] = b"0123456789"[(rest % 10) as usize];
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    let significant = &buf[start..];
    let places = rounded.places as usize;
    // Zero-padded to at least one integer digit, as `0.05` and `0.00`.
    let total = significant.len().max(places + 1);
    let pad = total - significant.len();
    let int_len = total - places;
    let digit = |at: usize| {
        at.checked_sub(pad)
            .and_then(|at| significant.get(at))
            .map_or('0', |&byte| char::from(byte))
    };
    let (marks, mark) = style.digit_groups.as_deref().map_or((0, ','), |groups| {
        (group_marks(int_len, groups), groups.mark)
    });
    for at in 0..int_len {
        if at < 64 && marks & (1 << at) != 0 {
            out.push(mark);
        }
        out.push(digit(at));
    }
    if places > 0 {
        out.push(style.decimal_mark.unwrap_or(DEFAULT_DECIMAL_MARK));
        out.extend((int_len..total).map(digit));
    }
}

/// Format a quantity per `style`: sign, digit grouping, decimal mark, and the
/// places [`display_places`] picks. `-` for negatives, after any symbol (the
/// symbol is [`format_amount`]'s business): `$-1,234.56`.
#[must_use]
pub fn format_dec(d: Dec, style: &AmountStyle, max_decimals: u32) -> String {
    let mut out = String::new();
    write_dec(&mut out, d, style, max_decimals);
    out
}

/// [`format_amount`] appended to `out`, with no allocation of its own.
pub fn write_amount(
    out: &mut String,
    commodity: &str,
    qty: Dec,
    style: &AmountStyle,
    max_decimals: u32,
) {
    let space = if style.spaced { " " } else { "" };
    if commodity.is_empty() {
        write_dec(out, qty, style, max_decimals);
        return;
    }
    match style.side {
        CommoditySide::Left => {
            out.push_str(commodity);
            out.push_str(space);
            write_dec(out, qty, style, max_decimals);
        }
        CommoditySide::Right => {
            write_dec(out, qty, style, max_decimals);
            out.push_str(space);
            out.push_str(commodity);
        }
    }
}

/// Format `qty` of `commodity` honouring the style's side, spacing, precision
/// and grouping: `$-1,234.56`, `45,00 EUR`. A commodity-less amount is just the
/// number. Pass [`MAX_DISPLAY_DECIMALS`] for money and [`MAX_QUANTITY_DECIMALS`]
/// for a unit count.
#[must_use]
pub fn format_amount(commodity: &str, qty: Dec, style: &AmountStyle, max_decimals: u32) -> String {
    let mut out = String::new();
    write_amount(&mut out, commodity, qty, style, max_decimals);
    out
}

/// A `commodity` directive declaring `style` for `commodity`, as
/// `commodity $1,000.00`: a thousand in that style, so the side, spacing,
/// marks, grouping and precision are all stated. What a file read apart from
/// the main journal writes, since hledger lends no directive across sibling
/// `-f` files (projection scenarios, the recognition file, an export).
///
/// A whole-number style ends in its decimal mark (`commodity 1.000, EUR`), or
/// the one its groups imply when it has none of its own: without it hledger
/// reads the group mark as the decimal one, and refuses `commodity 1000 EUR`.
#[must_use]
pub(crate) fn commodity_directive(commodity: &str, style: &AmountStyle) -> String {
    let thousand = Dec::new(1000 * 10_i128.pow(style.precision), style.precision);
    let mut number = format_dec(thousand, style, style.precision);
    if style.precision == 0 {
        number.push(
            style.decimal_mark.unwrap_or_else(|| {
                crate::parse::default_display_mark(style.digit_groups.as_deref())
            }),
        );
    }
    if commodity.is_empty() {
        return format!("commodity {number}");
    }
    let symbol = crate::edit::render_commodity(commodity);
    let space = if style.spaced { " " } else { "" };
    match style.side {
        CommoditySide::Left => format!("commodity {symbol}{space}{number}"),
        CommoditySide::Right => format!("commodity {number}{space}{symbol}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::sync::Arc;

    /// hledger 2.0.99 refuses `commodity 1000 JPY`, and under `commodity
    /// ¥1,000` reads `¥1,500` as 1.5.
    #[test]
    fn a_whole_number_directive_ends_in_its_decimal_mark() {
        for directive in [
            "commodity 1000. JPY",
            "commodity ¥1,000.",
            "commodity 1.000, EUR",
            "commodity $1,000.00",
        ] {
            let journal = crate::parse::parse_journal(&format!("{directive}\n"), "c.journal")
                .expect("it parses");
            let (commodity, style) = &journal.commodity_styles[0];
            assert_eq!(commodity_directive(&commodity.0, style), directive);
        }
    }

    fn usd() -> AmountStyle {
        AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: Some(Arc::new(DigitGroups {
                mark: ',',
                sizes: vec![3],
            })),
            precision: 2,
        }
    }

    #[test]
    fn money_is_capped_at_two_places_and_grouped() {
        let style = usd();
        assert_eq!(
            format_amount("$", Dec::new(-123_456_789, 3), &style, MAX_DISPLAY_DECIMALS),
            "$-123,456.79"
        );
        assert_eq!(
            format_amount("$", Dec::new(5, 0), &style, MAX_DISPLAY_DECIMALS),
            "$5.00"
        );
    }

    #[test]
    fn a_value_the_cap_would_zero_is_relaxed_not_deleted() {
        let style = usd();
        assert_eq!(
            display_places(Dec::new(12_345, 8), 2, MAX_DISPLAY_DECIMALS),
            8
        );
        assert_eq!(
            format_dec(Dec::new(12_345, 8), &style, MAX_DISPLAY_DECIMALS),
            "0.00012345"
        );
        // Below 1e-8 there is no digit to reveal: keep the short zero.
        assert_eq!(
            format_dec(Dec::new(1, 10), &style, MAX_DISPLAY_DECIMALS),
            "0.00"
        );
    }

    #[test]
    fn half_away_from_zero_both_signs() {
        let style = usd();
        assert_eq!(
            format_dec(Dec::new(5, 3), &style, MAX_DISPLAY_DECIMALS),
            "0.01"
        );
        assert_eq!(
            format_dec(Dec::new(-5, 3), &style, MAX_DISPLAY_DECIMALS),
            "-0.01"
        );
        // Would round to zero at two places, so the places are relaxed.
        assert_eq!(
            format_dec(Dec::new(-4, 3), &style, MAX_DISPLAY_DECIMALS),
            "-0.004"
        );
        // Below 1e-8 it really is zero: no stray minus sign.
        assert_eq!(
            format_dec(Dec::new(-1, 10), &style, MAX_DISPLAY_DECIMALS),
            "0.00"
        );
    }

    #[test]
    fn indian_grouping_repeats_the_last_size() {
        let groups = DigitGroups {
            mark: ',',
            sizes: vec![3, 2],
        };
        assert_eq!(group_digits("123456789", &groups), "12,34,56,789");
    }

    #[test]
    fn right_side_spaced_with_comma_mark() {
        let style = AmountStyle {
            side: CommoditySide::Right,
            spaced: true,
            decimal_mark: Some(','),
            digit_groups: Some(Arc::new(DigitGroups {
                mark: '.',
                sizes: vec![3],
            })),
            precision: 2,
        };
        assert_eq!(
            format_amount("EUR", Dec::new(123_456, 2), &style, MAX_DISPLAY_DECIMALS),
            "1.234,56 EUR"
        );
        assert_eq!(
            format_amount("", Dec::new(123_456, 2), &style, MAX_DISPLAY_DECIMALS),
            "1.234,56"
        );
    }

    /// The String-building `format_dec` that [`write_dec`] replaced, kept
    /// verbatim as the reference it must match.
    fn reference_format_dec(d: Dec, style: &AmountStyle, max_decimals: u32) -> String {
        let rounded = round_display(d, display_places(d, style.precision, max_decimals));
        let negative = rounded.mantissa < 0;
        let places = rounded.places as usize;
        let digits = format!(
            "{:0>width$}",
            rounded.mantissa.unsigned_abs(),
            width = places + 1
        );
        let (int_digits, frac_digits) = digits.split_at(digits.len() - places);
        let int_part = style.digit_groups.as_deref().map_or_else(
            || int_digits.to_string(),
            |groups| group_digits(int_digits, groups),
        );
        let frac_part = if frac_digits.is_empty() {
            String::new()
        } else {
            format!(
                "{}{frac_digits}",
                style.decimal_mark.unwrap_or(DEFAULT_DECIMAL_MARK)
            )
        };
        format!("{}{int_part}{frac_part}", if negative { "-" } else { "" })
    }

    /// The String-building `format_amount` that [`write_amount`] replaced.
    fn reference_format_amount(
        commodity: &str,
        qty: Dec,
        style: &AmountStyle,
        max_decimals: u32,
    ) -> String {
        let number = reference_format_dec(qty, style, max_decimals);
        if commodity.is_empty() {
            return number;
        }
        let space = if style.spaced { " " } else { "" };
        match style.side {
            CommoditySide::Left => format!("{commodity}{space}{number}"),
            CommoditySide::Right => format!("{number}{space}{commodity}"),
        }
    }

    fn arb_style() -> impl Strategy<Value = AmountStyle> {
        let groups = prop_oneof![
            Just(None),
            (
                prop_oneof![Just(','), Just('.'), Just(' '), Just('\u{a0}'), Just('\'')],
                proptest::collection::vec(0_u8..5, 0..4),
            )
                .prop_map(|(mark, sizes)| Some(Arc::new(DigitGroups { mark, sizes }))),
        ];
        (
            prop_oneof![Just(CommoditySide::Left), Just(CommoditySide::Right)],
            any::<bool>(),
            prop_oneof![Just(None), Just(Some('.')), Just(Some(','))],
            groups,
            0_u32..12,
        )
            .prop_map(|(side, spaced, decimal_mark, digit_groups, precision)| {
                AmountStyle {
                    side,
                    spaced,
                    decimal_mark,
                    digit_groups,
                    precision,
                }
            })
    }

    fn arb_dec() -> impl Strategy<Value = Dec> {
        let mantissa = prop_oneof![
            Just(0_i128),
            -1_000_i128..1_000,
            -10_000_000_000_i128..10_000_000_000,
            any::<i128>(),
            Just(i128::MAX),
            Just(i128::MIN),
        ];
        (mantissa, prop_oneof![0_u32..12, 0_u32..45])
            .prop_map(|(mantissa, places)| Dec::new(mantissa, places))
    }

    proptest! {
        #[test]
        fn write_variants_match_the_string_builders(
            d in arb_dec(),
            style in arb_style(),
            max in prop_oneof![
                Just(MAX_DISPLAY_DECIMALS),
                Just(MAX_QUANTITY_DECIMALS),
                Just(u32::MAX),
                0_u32..12,
            ],
            commodity in prop_oneof![Just(""), Just("$"), Just("EUR"), Just("\"a b\""), Just("€")],
            prefix in prop_oneof![Just(""), Just("x, ")],
        ) {
            prop_assert_eq!(format_dec(d, &style, max), reference_format_dec(d, &style, max));
            let mut out = prefix.to_string();
            write_amount(&mut out, commodity, d, &style, max);
            prop_assert_eq!(
                out,
                format!("{prefix}{}", reference_format_amount(commodity, d, &style, max))
            );
        }
    }

    #[test]
    fn write_variants_match_on_the_edges() {
        let comma = AmountStyle {
            side: CommoditySide::Right,
            spaced: true,
            decimal_mark: Some(','),
            digit_groups: Some(Arc::new(DigitGroups {
                mark: '.',
                sizes: vec![3, 2],
            })),
            precision: 4,
        };
        let bare = AmountStyle {
            decimal_mark: None,
            digit_groups: None,
            precision: 0,
            ..usd()
        };
        for style in [usd(), comma, bare] {
            for d in [
                Dec::zero(),
                Dec::new(0, 5),
                Dec::new(-1, 10),
                Dec::new(-4, 3),
                Dec::new(5, 3),
                Dec::new(-123_456_789, 3),
                Dec::new(1_234_567_890_123, 0),
                Dec::new(i128::MAX, 0),
                Dec::new(i128::MIN, 0),
                Dec::new(i128::MIN, 40),
            ] {
                for max in [0, MAX_DISPLAY_DECIMALS, MAX_QUANTITY_DECIMALS, u32::MAX] {
                    assert_eq!(
                        format_amount("$", d, &style, max),
                        reference_format_amount("$", d, &style, max),
                        "{d:?} {style:?} {max}"
                    );
                }
            }
        }
    }

    #[test]
    fn unrepresentable_rescale_renders_at_the_values_own_scale() {
        let style = AmountStyle {
            precision: 2,
            ..usd()
        };
        let huge = Dec::new(i128::MAX, 0);
        let text = format_dec(huge, &style, MAX_DISPLAY_DECIMALS);
        assert!(
            text.ends_with("727"),
            "rendered without inventing digits: {text}"
        );
    }
}
