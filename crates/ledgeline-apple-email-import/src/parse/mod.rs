//! An email's bytes → a [`Receipt`]: MIME (mail-parser) → HTML → layout.
//!
//! Only `Your receipt from Apple.` from `no_reply@email.apple.com` is a
//! receipt. Everything else Apple sends (marketing, developer mail,
//! "Subscription Renewal" notices, Apple Store orders) is ignored, not
//! rejected.

mod html;
mod itemized;
mod renewal;
mod storefront;

use mail_parser::MessageParser;
use scraper::Html;

use crate::error::ReceiptError;
use crate::receipt::{Country, Receipt, Symbols};

/// The subject every receipt starts with (Apple ends it with a full stop).
pub const RECEIPT_SUBJECT: &str = "Your receipt from Apple";
/// The only sender receipts come from.
pub const RECEIPT_SENDER: &str = "no_reply@email.apple.com";

/// Whether these headers are a receipt's.
#[must_use]
pub fn is_receipt(subject: Option<&str>, from: Option<&str>) -> bool {
    subject.is_some_and(|s| s.trim_start().starts_with(RECEIPT_SUBJECT))
        && from.is_some_and(|f| f.trim().eq_ignore_ascii_case(RECEIPT_SENDER))
}

/// The receipt in an email: `Ok(None)` when it isn't a receipt email at all.
///
/// # Errors
/// A receipt email that can't be read or matches neither layout. The
/// arithmetic checks are separate ([`Receipt::check`]).
pub fn parse_email(bytes: &[u8]) -> Result<Option<Receipt>, ReceiptError> {
    parse_email_in(bytes, &Symbols::default())
}

/// [`parse_email`], reading currency symbols as `symbols` says.
///
/// # Errors
/// As [`parse_email`].
pub fn parse_email_in(bytes: &[u8], symbols: &Symbols) -> Result<Option<Receipt>, ReceiptError> {
    let message = MessageParser::new()
        .parse(bytes)
        .ok_or(ReceiptError::NotMime)?;
    let from = message.from();
    let sender = from
        .as_ref()
        .and_then(|f| f.first())
        .and_then(|m| m.address());
    if !is_receipt(message.subject(), sender) {
        return Ok(None);
    }
    let country = message
        .headers()
        .value("X-Country")
        .and_then(|value| value.as_text().and_then(Country::new));
    let html = message.body_html(0).ok_or(ReceiptError::NoHtml)?;
    parse_html_from(&html, symbols, country).map(Some)
}

/// A receipt's HTML → the receipt, by whichever layout it is.
///
/// # Errors
/// Neither layout, or a field the layout requires is missing or unreadable.
pub fn parse_html(html: &str) -> Result<Receipt, ReceiptError> {
    parse_html_in(html, &Symbols::default())
}

/// [`parse_html`], reading currency symbols as `symbols` says.
///
/// # Errors
/// As [`parse_html`].
pub fn parse_html_in(html: &str, symbols: &Symbols) -> Result<Receipt, ReceiptError> {
    parse_html_from(html, symbols, None)
}

/// [`parse_html_in`], with the storefront country the email's headers name.
/// A bare `$` or `¥` reads as the receipt's storefront currency when
/// `symbols` sets none and the receipt and `header` agree on one country.
fn parse_html_from(
    html: &str,
    symbols: &Symbols,
    header: Option<Country>,
) -> Result<Receipt, ReceiptError> {
    let doc = Html::parse_document(html);
    let has = |css: &str| html::selector(css).map(|s| doc.select(&s).next().is_some());
    let storefront = storefront::country(&doc, header);
    let symbols = symbols.in_country(storefront.clone());
    let receipt = if has("div.aapl-desktop-div td.item-cell")? {
        itemized::parse(&doc, &symbols)
    } else if has("div.billing-information")? && has("td.subscription-lockup__content")? {
        renewal::parse(&doc, &symbols)
    } else {
        Err(ReceiptError::UnknownLayout)
    }?;
    Ok(Receipt {
        storefront,
        ..receipt
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_apples_receipt_subject_and_sender_count() {
        let sender = Some("no_reply@email.apple.com");
        assert!(is_receipt(Some("Your receipt from Apple."), sender));
        assert!(is_receipt(
            Some("Your receipt from Apple."),
            Some("No_Reply@Email.Apple.com")
        ));
        assert!(!is_receipt(Some("Your Subscription Renewal"), sender));
        assert!(!is_receipt(Some("Fwd: Your receipt from Apple."), sender));
        assert!(!is_receipt(
            Some("Your receipt from Apple."),
            Some("someone@example.com")
        ));
        assert!(!is_receipt(None, sender));
    }

    #[test]
    fn html_without_either_layout_is_rejected() {
        assert_eq!(
            parse_html("<html><body><p>Hello</p></body></html>"),
            Err(ReceiptError::UnknownLayout)
        );
    }
}
