//! A commodity's amounts as an Excel number format: `"$"#,##0.00`,
//! `#,##0.00" €"`, `#,##0.0 "mi"`.
//!
//! The format says where the symbol goes, whether a space keeps it apart and
//! how many decimals there are, as the journal does. The marks are Excel's to
//! choose: a format is always written with `,` and `.`, and shows as
//! `1.234,56` to a reader whose computer writes numbers that way.

use ledgeline_core::model::CommoditySide;

/// The longest symbol written into a format (Excel's limit for the whole
/// format is 255 characters).
const MAX_SYMBOL: usize = 40;

/// The Excel number format for amounts of `commodity` at `places` decimals.
/// A commodity with a character that isn't safe in one ([`is_safe`]) is left
/// out of it, so its numbers show bare.
#[must_use]
pub fn number_format(commodity: &str, side: CommoditySide, spaced: bool, places: u32) -> String {
    let decimals = usize::try_from(places).unwrap_or(0).min(30);
    let number = if decimals == 0 {
        "#,##0".to_string()
    } else {
        format!("#,##0.{}", "0".repeat(decimals))
    };
    if commodity.is_empty()
        || commodity.chars().count() > MAX_SYMBOL
        || !commodity.chars().all(is_safe)
    {
        return number;
    }
    // Always quoted, so a letter in it is never a placeholder (`d`, `h`, `E`)
    // and a `%` never multiplies.
    match (side, spaced) {
        (CommoditySide::Left, false) => format!("\"{commodity}\"{number}"),
        (CommoditySide::Left, true) => format!("\"{commodity} \"{number}"),
        (CommoditySide::Right, false) => format!("{number}\"{commodity}\""),
        (CommoditySide::Right, true) => format!("{number}\" {commodity}\""),
    }
}

/// Whether `c` may stand in a format's quoted text: letters, digits,
/// currency symbols and plain punctuation. An allowlist, because the text
/// comes from a journal and Excel calls a workbook with a format it can't read
/// damaged: a quote would end the text, and `;`, `[`, `\`, `*`, `_` and `@`
/// mean something outside it.
fn is_safe(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '\u{20a0}'..='\u{20cf}' | '$' | '¢' | '£' | '¤' | '¥')
        || matches!(c, ' ' | '.' | '-' | '/' | '%' | '°' | '&')
}

#[cfg(test)]
mod tests {
    use super::*;
    use CommoditySide::{Left, Right};

    #[test]
    fn the_symbol_goes_where_the_journal_puts_it() {
        assert_eq!(number_format("$", Left, false, 2), "\"$\"#,##0.00");
        assert_eq!(number_format("CHF", Left, true, 2), "\"CHF \"#,##0.00");
        assert_eq!(number_format("€", Right, true, 2), "#,##0.00\" €\"");
        assert_eq!(number_format("%", Right, false, 1), "#,##0.0\"%\"");
        assert_eq!(number_format("h", Right, false, 0), "#,##0\"h\"");
        assert_eq!(number_format("₹", Left, false, 0), "\"₹\"#,##0");
        assert_eq!(number_format("zł", Right, true, 2), "#,##0.00\" zł\"");
        assert_eq!(number_format("", Left, false, 0), "#,##0");
    }

    #[test]
    fn a_symbol_that_could_break_the_format_is_left_out() {
        for hostile in ["a\"b", "x;y", "[Red]", "\\", "*", "_", "@", "a\nb"] {
            assert_eq!(number_format(hostile, Left, false, 2), "#,##0.00");
        }
        assert_eq!(number_format(&"x".repeat(300), Right, true, 0), "#,##0");
    }
}
