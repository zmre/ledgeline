//! Intraday valuation: today's point priced with a delayed
//! market quote instead of the journal's last close.
//!
//! The quotes themselves live in the server's memory, never in a journal. All
//! this module does is turn the ones dated today into `P` directives that a
//! caller APPENDS to the journal's own price list for one computation, so
//! every Holdings number — table, totals, gains, the chart's last point — is
//! the ordinary engine run over a slightly longer price list. Appending is
//! what makes a quote win: the price lookups break a same-date tie in favour
//! of the LAST directive declared, so a live quote overrides a close already
//! recorded for today, and nothing dated before today can see it at all.

use std::path::PathBuf;

use crate::decimal::Dec;
use crate::model::{Amount, Commodity, PriceDirective};
use crate::reports::prices::{PriceDb, PriceSet};

use super::commodities::CurrencyCodes;

/// One cached quote, as the caller has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveQuote {
    /// The journal's commodity symbol (not the source's ticker).
    pub symbol: String,
    /// Per-unit price, in `currency`.
    pub price: Dec,
    /// The exchange's calendar date for the quote, `YYYY-MM-DD`.
    pub date: String,
    /// The quote's ISO currency (`USD`), when the source said.
    pub currency: Option<String>,
}

/// Where a live directive says it came from. Never a real file: nothing that
/// reads `source_file` may ever be pointed at one to write.
const LIVE_SOURCE: &str = "<live quote>";

/// The `P` directives that price `quotes` dated `today` — to be appended
/// after `prices` (see the module docs).
///
/// Each symbol is priced in the commodity the journal ALREADY prices it in,
/// from its latest `P` directive dated on or before `today`, exactly the way
/// the Update prices button records a close. A symbol the journal has never
/// priced is skipped: there is no established commodity to put it in, and
/// guessing one could change what the whole report is valued in.
///
/// A quote whose currency visibly disagrees with that commodity is skipped
/// too, rather than written down as the wrong money. It fits when the
/// commodity stands for the quote's ISO code in this journal (`codes`: `$` is
/// `USD`, or `CAD` where a `currency:` tag says so), or is an untagged glyph
/// naming it among others (`¥` takes JPY and CNY, see
/// [`CurrencyCodes::fits`]); a quote in hundredths (`GBp`) fits its currency
/// (`£`) and is divided down. Bare numbers fit only the currency their
/// `currency:` tag names. A quote with no currency is trusted, as the button
/// trusts it.
#[must_use]
pub fn live_price_directives(
    prices: &(impl PriceSet + ?Sized),
    quotes: &[LiveQuote],
    today: &str,
    codes: &CurrencyCodes,
) -> Vec<PriceDirective> {
    let db = PriceDb::from_source(prices);
    quotes
        .iter()
        .filter(|quote| quote.date == today)
        .filter_map(|quote| {
            // The latest price dated `<= today`; on a date tie the one
            // declared last, matching the engine's own lookups.
            let template = db.lookup(&Commodity(quote.symbol.clone()), today)?;
            let target = template.commodity;
            let quantity = match quote.currency.as_deref() {
                None => quote.price,
                Some(currency) => codes
                    .quote_in(currency, &target.0)?
                    .to_major(quote.price)
                    .ok()?,
            };
            Some(PriceDirective {
                date: today.to_string(),
                commodity: Commodity(quote.symbol.clone()),
                price: Amount {
                    commodity_as_written: None,
                    commodity: target.clone(),
                    quantity,
                    style: template.style.clone(),
                    cost: None,
                    lot: None,
                },
                source_file: PathBuf::from(LIVE_SOURCE),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdings::test_helpers::pd;

    fn quote(symbol: &str, cents: i128, date: &str, currency: Option<&str>) -> LiveQuote {
        LiveQuote {
            symbol: symbol.to_string(),
            price: Dec::new(cents, 2),
            date: date.to_string(),
            currency: currency.map(str::to_string),
        }
    }

    /// No `currency:` tags: the built-in table alone.
    fn untagged() -> CurrencyCodes {
        CurrencyCodes::default()
    }

    fn tagged(symbol: &str, code: &str) -> CurrencyCodes {
        CurrencyCodes::from_tags(&[(
            Commodity(symbol.to_string()),
            vec![("currency".to_string(), code.to_string())],
        )])
    }

    #[test]
    fn a_quote_dated_today_is_priced_in_the_journals_own_commodity() {
        let prices = vec![pd("2026-11-20", "VTI", 30000, "$")];
        let live = live_price_directives(
            &prices,
            &[quote("VTI", 29500, "2026-11-26", Some("USD"))],
            "2026-11-26",
            &untagged(),
        );
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].date, "2026-11-26");
        assert_eq!(live[0].commodity.0, "VTI");
        assert_eq!(live[0].price.commodity.0, "$");
        assert_eq!(live[0].price.quantity, Dec::new(29500, 2));
    }

    #[test]
    fn yesterdays_quote_and_a_never_priced_symbol_are_skipped() {
        let prices = vec![pd("2026-11-20", "VTI", 30000, "$")];
        let live = live_price_directives(
            &prices,
            &[
                quote("VTI", 29500, "2026-11-25", Some("USD")),
                quote("AAPL", 20000, "2026-11-26", Some("USD")),
            ],
            "2026-11-26",
            &untagged(),
        );
        assert!(live.is_empty());
    }

    #[test]
    fn a_quote_in_the_wrong_currency_is_never_written_down_as_the_journals() {
        let prices = vec![
            pd("2026-11-20", "SAP", 20000, "$"),
            pd("2026-11-20", "AAPL", 20000, "€"),
        ];
        let live = live_price_directives(
            &prices,
            &[
                quote("SAP", 20100, "2026-11-26", Some("EUR")),
                quote("AAPL", 20100, "2026-11-26", Some("USD")),
            ],
            "2026-11-26",
            &untagged(),
        );
        assert!(live.is_empty(), "{live:?}");
    }

    /// The journal's glyphs fit the codes they stand for: `€` is EUR and `₹`
    /// is INR, not only a commodity literally named `EUR`.
    #[test]
    fn a_glyph_fits_the_code_it_stands_for() {
        let prices = vec![
            pd("2026-11-20", "SAP", 20000, "€"),
            pd("2026-11-20", "INFY", 150_000, "₹"),
            pd("2026-11-20", "NESN", 9000, "CHF"),
        ];
        let live = live_price_directives(
            &prices,
            &[
                quote("SAP", 20100, "2026-11-26", Some("EUR")),
                quote("INFY", 151_000, "2026-11-26", Some("INR")),
                quote("NESN", 9100, "2026-11-26", Some("CHF")),
            ],
            "2026-11-26",
            &untagged(),
        );
        let priced: Vec<(&str, &str)> = live
            .iter()
            .map(|p| (p.commodity.0.as_str(), p.price.commodity.0.as_str()))
            .collect();
        assert_eq!(priced, [("SAP", "€"), ("INFY", "₹"), ("NESN", "CHF")]);
    }

    /// A London quote in pence is the pound's, divided by 100.
    #[test]
    fn a_quote_in_pence_is_written_in_pounds() {
        let prices = vec![
            pd("2026-11-20", "VOD", 70, "£"),
            pd("2026-11-20", "BARC", 200, "GBP"),
        ];
        let live = live_price_directives(
            &prices,
            &[
                // 7,100.00p and 210.50p.
                quote("VOD", 710_000, "2026-11-26", Some("GBp")),
                quote("BARC", 21050, "2026-11-26", Some("GBp")),
            ],
            "2026-11-26",
            &untagged(),
        );
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].price.commodity.0, "£");
        assert_eq!(live[0].price.quantity, Dec::new(71, 0));
        assert_eq!(live[1].price.commodity.0, "GBP");
        assert_eq!(live[1].price.quantity, Dec::new(2105, 3));
    }

    /// In a book whose `$` is the Canadian dollar, a US-dollar quote does
    /// not fit `$`, and a Canadian one does.
    #[test]
    fn a_currency_tag_decides_what_a_dollar_quote_fits() {
        let prices = vec![
            pd("2026-11-20", "AAPL", 30000, "$"),
            pd("2026-11-20", "SHOP", 15000, "$"),
        ];
        let live = live_price_directives(
            &prices,
            &[
                quote("AAPL", 29500, "2026-11-26", Some("USD")),
                quote("SHOP", 15100, "2026-11-26", Some("CAD")),
            ],
            "2026-11-26",
            &tagged("$", "CAD"),
        );
        let symbols: Vec<&str> = live.iter().map(|p| p.commodity.0.as_str()).collect();
        assert_eq!(symbols, ["SHOP"]);
    }

    /// An untagged `¥` takes yen and yuan quotes, and no others.
    #[test]
    fn an_untagged_yen_takes_yen_and_yuan_quotes() {
        let prices = vec![
            pd("2026-11-20", "7203.T", 250_000, "¥"),
            pd("2026-11-20", "BABA", 8_000, "¥"),
            pd("2026-11-20", "AAPL", 3_000_000, "¥"),
        ];
        let live = live_price_directives(
            &prices,
            &[
                quote("7203.T", 251_000, "2026-11-26", Some("JPY")),
                quote("BABA", 8_100, "2026-11-26", Some("CNY")),
                quote("AAPL", 20_000, "2026-11-26", Some("USD")),
            ],
            "2026-11-26",
            &untagged(),
        );
        let priced: Vec<(&str, &str)> = live
            .iter()
            .map(|p| (p.commodity.0.as_str(), p.price.commodity.0.as_str()))
            .collect();
        assert_eq!(priced, [("7203.T", "¥"), ("BABA", "¥")]);
    }

    /// Bare numbers say no currency until a tag names one.
    #[test]
    fn bare_numbers_take_the_quotes_their_tag_names() {
        let prices = vec![pd("2026-11-20", "VTI", 30000, "")];
        let today = [quote("VTI", 29500, "2026-11-26", Some("USD"))];
        assert!(live_price_directives(&prices, &today, "2026-11-26", &untagged()).is_empty());
        let live = live_price_directives(&prices, &today, "2026-11-26", &tagged("", "usd"));
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].price.commodity.0, "");
    }

    #[test]
    fn the_latest_directive_decides_the_commodity() {
        let prices = vec![
            pd("2026-01-02", "VTI", 25000, "EUR"),
            pd("2026-11-20", "VTI", 30000, "$"),
            pd("2026-12-31", "VTI", 1, "GBP"), // after today: not a template
        ];
        let live = live_price_directives(
            &prices,
            &[quote("VTI", 29500, "2026-11-26", None)],
            "2026-11-26",
            &untagged(),
        );
        assert_eq!(live[0].price.commodity.0, "$");
    }
}
