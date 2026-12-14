//! Small DOM helpers shared by both layouts: selectors, text, and the field
//! formats Apple prints (dates, money, the masked card).

use chrono::NaiveDate;
use scraper::{ElementRef, Selector};

use crate::error::ReceiptError;
use crate::receipt::{Currency, Money, Payment, Symbols};

/// A CSS selector. The ones used here are constants, so a failure is a bug,
/// but it is reported as a rejected receipt rather than a panic.
pub(crate) fn selector(css: &str) -> Result<Selector, ReceiptError> {
    Selector::parse(css).map_err(|_| ReceiptError::bad("selector", css))
}

/// Runs of whitespace (NBSP included) collapsed to one space, trimmed.
pub(crate) fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// All of an element's text, cleaned.
pub(crate) fn text(element: ElementRef<'_>) -> String {
    clean(&element.text().collect::<String>())
}

/// An element's text nodes, each cleaned, empty ones dropped: the visual
/// lines of a `<span>LABEL</span><br>value` cell.
pub(crate) fn lines(element: ElementRef<'_>) -> Vec<String> {
    element
        .text()
        .map(clean)
        .filter(|line| !line.is_empty())
        .collect()
}

/// The element's direct element children.
pub(crate) fn children(element: ElementRef<'_>) -> impl Iterator<Item = ElementRef<'_>> {
    element.children().filter_map(ElementRef::wrap)
}

/// Whether the element carries `class`.
pub(crate) fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element.value().classes().any(|c| c == class)
}

/// The first descendant matching `css`, as cleaned text; `None` when absent
/// or empty.
pub(crate) fn first_text(
    element: ElementRef<'_>,
    css: &str,
) -> Result<Option<String>, ReceiptError> {
    Ok(element
        .select(&selector(css)?)
        .next()
        .map(text)
        .filter(|t| !t.is_empty()))
}

/// `Oct 18, 2026` or `October 18, 2026`.
pub(crate) fn parse_date(field: &'static str, text: &str) -> Result<NaiveDate, ReceiptError> {
    let text = clean(text);
    ["%B %d, %Y", "%b %d, %Y"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(&text, format).ok())
        .ok_or_else(|| ReceiptError::bad(field, text))
}

/// `Renews Nov 14, 2026` → the date.
pub(crate) fn parse_renews(line: &str) -> Option<Result<NaiveDate, ReceiptError>> {
    line.strip_prefix("Renews ")
        .map(|date| parse_date("renewal date", date))
}

pub(crate) fn parse_money(
    field: &'static str,
    text: &str,
    symbols: &Symbols,
) -> Result<Money, ReceiptError> {
    Money::parse_in(text, symbols).ok_or_else(|| ReceiptError::bad(field, clean(text)))
}

/// The one currency all of a receipt's amounts share.
pub(crate) fn one_currency<'a>(
    amounts: impl IntoIterator<Item = &'a Money>,
) -> Result<Currency, ReceiptError> {
    let currencies: Vec<&Currency> = amounts.into_iter().map(|money| &money.currency).collect();
    match currencies.split_first() {
        Some((first, rest)) if rest.iter().all(|c| c == first) => Ok((*first).clone()),
        Some(_) => Err(ReceiptError::Unsupported("mixed currencies".to_string())),
        None => Err(ReceiptError::Missing("amounts")),
    }
}

/// `Visa •••• 4242 (Apple Pay)` (renewal) or `Visa .... 4242 (Apple Pay)`
/// (itemized) → `Visa 4242`, Apple Pay. Anything else is kept as written.
pub(crate) fn parse_payment(text: &str) -> Payment {
    let text = clean(text);
    let (body, apple_pay) = match text.strip_suffix("(Apple Pay)") {
        Some(body) => (body.trim_end().to_string(), true),
        None => (text.clone(), false),
    };
    let last4_at = body.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (before, last4) = body.split_at(last4_at);
    let brand =
        before.trim_end_matches(|c: char| matches!(c, '•' | '.' | '*') || c.is_whitespace());
    let masked = brand.len() < before.trim_end().len();
    let method = if masked && !brand.is_empty() && !last4.is_empty() {
        format!("{brand} {last4}")
    } else {
        body
    };
    Payment { method, apple_pay }
}

/// The value of `key` in a link's query string.
pub(crate) fn query_param<'a>(href: &'a str, key: &str) -> Option<&'a str> {
    href.split_once('?')?
        .1
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_masks_are_normalised() {
        let p = parse_payment("Visa •••• 4242 (Apple Pay)");
        assert_eq!((p.method.as_str(), p.apple_pay), ("Visa 4242", true));
        let p = parse_payment(" Visa .... 4242 (Apple Pay)");
        assert_eq!((p.method.as_str(), p.apple_pay), ("Visa 4242", true));
        let p = parse_payment("Mastercard •••• 0005");
        assert_eq!((p.method.as_str(), p.apple_pay), ("Mastercard 0005", false));
        let p = parse_payment("Apple Account Balance");
        assert_eq!(p.method, "Apple Account Balance");
    }

    #[test]
    fn dates_take_long_or_short_months() {
        let want = NaiveDate::from_ymd_opt(2026, 9, 9);
        assert_eq!(parse_date("d", "Sep 9, 2026").ok(), want);
        assert_eq!(parse_date("d", "September 9, 2026").ok(), want);
        assert_eq!(parse_date("d", " September  09, 2026 ").ok(), want);
        assert!(parse_date("d", "2026-09-09").is_err());
        assert_eq!(
            parse_renews("Renews Oct 8, 2026").and_then(Result::ok),
            NaiveDate::from_ymd_opt(2026, 10, 8)
        );
        assert!(parse_renews("In-App Purchase").is_none());
    }

    #[test]
    fn query_params_are_found_by_exact_key() {
        let href = "https://x.invalid/wa/reportAProblem?a=123&cc=us&pli=456&s=1";
        assert_eq!(query_param(href, "a"), Some("123"));
        assert_eq!(query_param(href, "pli"), Some("456"));
        assert_eq!(query_param(href, "p"), None);
    }
}
