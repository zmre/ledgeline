//! What a receipt says, as domain types: the order and its line items, money
//! as integer cents, and the arithmetic checks a receipt must pass before any
//! row of it is written.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, Sub};

use chrono::NaiveDate;

use crate::error::ReceiptError;

/// An amount of money in cents. Never a float.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cents(pub i64);

impl Cents {
    pub const ZERO: Cents = Cents(0);

    /// Whether this is exactly zero.
    #[must_use]
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Add for Cents {
    type Output = Cents;
    fn add(self, rhs: Cents) -> Cents {
        Cents(self.0 + rhs.0)
    }
}

impl Sub for Cents {
    type Output = Cents;
    fn sub(self, rhs: Cents) -> Cents {
        Cents(self.0 - rhs.0)
    }
}

impl Sum for Cents {
    fn sum<I: Iterator<Item = Cents>>(iter: I) -> Cents {
        iter.fold(Cents::ZERO, Add::add)
    }
}

impl<'a> Sum<&'a Cents> for Cents {
    fn sum<I: Iterator<Item = &'a Cents>>(iter: I) -> Cents {
        iter.copied().sum()
    }
}

/// `12.34`, `-0.05`: plain decimal, no symbol, no grouping, as hledger reads it.
impl fmt::Display for Cents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        write!(f, "{sign}{}.{:02}", abs / 100, abs % 100)
    }
}

/// An ISO 4217 code, e.g. `USD`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Currency(pub String);

impl Currency {
    /// The code for a symbol Apple prints before an amount. Only USD is
    /// tested; the others are the unambiguous single-symbol storefronts.
    #[must_use]
    pub fn from_symbol(symbol: &str) -> Option<Currency> {
        let code = match symbol {
            "$" => "USD",
            "£" => "GBP",
            "€" => "EUR",
            "¥" => "JPY",
            _ => return None,
        };
        Some(Currency(code.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Money as printed on the receipt: a currency and an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Money {
    pub currency: Currency,
    pub cents: Cents,
}

impl Money {
    /// `$1,234.56` → USD 123456. Two decimals or none (`$5`); a leading `-`
    /// is accepted so a credit is reported as negative rather than misread.
    #[must_use]
    pub fn parse(text: &str) -> Option<Money> {
        let text = text.trim();
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, text),
        };
        let digits_at = text.find(|c: char| c.is_ascii_digit())?;
        let currency = Currency::from_symbol(text[..digits_at].trim())?;
        let number: String = text[digits_at..].chars().filter(|c| *c != ',').collect();
        let (whole, frac) = match number.split_once('.') {
            Some((whole, frac)) if frac.len() == 2 => (whole, frac),
            Some(_) => return None,
            None => (number.as_str(), "00"),
        };
        if whole.is_empty()
            || !whole
                .bytes()
                .chain(frac.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let cents = whole.parse::<i64>().ok()?.checked_mul(100)? + frac.parse::<i64>().ok()?;
        Some(Money {
            currency,
            cents: Cents(if negative { -cents } else { cents }),
        })
    }
}

/// Apple's order id, e.g. `MABC123XYZ`. Becomes the hledger `code`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderId(String);

impl OrderId {
    /// Upper-case letters and digits, 6–20 of them.
    #[must_use]
    pub fn new(text: &str) -> Option<OrderId> {
        let text = text.trim();
        let ok = (6..=20).contains(&text.len())
            && text
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        ok.then(|| OrderId(text.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Apple's document number, all digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocumentNo(String);

impl DocumentNo {
    #[must_use]
    pub fn new(text: &str) -> Option<DocumentNo> {
        let text = text.trim();
        let ok = !text.is_empty() && text.len() <= 32 && text.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| DocumentNo(text.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The App Store / Apple TV content id: the `a=` of a Report-a-Problem link.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentId(String);

impl ContentId {
    #[must_use]
    pub fn new(text: &str) -> Option<ContentId> {
        let ok = !text.is_empty() && text.len() <= 32 && text.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| ContentId(text.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which of Apple's two receipt templates the email used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Store sections, kinds, devices and Report-a-Problem ids.
    Itemized,
    /// The plain renewal / single-purchase template.
    Renewal,
}

/// How the receipt was paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    /// `Visa 4242`, or Apple's text as-is when it isn't a masked card.
    pub method: String,
    pub apple_pay: bool,
}

/// How often a subscription renews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Weekly,
    Monthly,
    Annual,
}

impl Period {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Period::Weekly => "weekly",
            Period::Monthly => "monthly",
            Period::Annual => "annual",
        }
    }

    /// `Monthly`, `Annual`, `Yearly`, `Weekly` (any case).
    fn from_word(word: &str) -> Option<Period> {
        match word.trim().to_ascii_lowercase().as_str() {
            "weekly" => Some(Period::Weekly),
            "monthly" => Some(Period::Monthly),
            "annual" | "yearly" => Some(Period::Annual),
            _ => None,
        }
    }

    /// The period an item names: a trailing `(Monthly)`-style suffix or the
    /// whole text being one (`Annual`).
    #[must_use]
    pub fn from_item(item: &str) -> Option<Period> {
        period_suffix(item)
            .map(|(_, period)| period)
            .or_else(|| Period::from_word(item))
    }

    /// The period implied by the gap to the renewal date: ~a month or ~a year.
    #[must_use]
    pub fn from_gap(from: NaiveDate, to: NaiveDate) -> Option<Period> {
        match (to - from).num_days() {
            6..=8 => Some(Period::Weekly),
            27..=32 => Some(Period::Monthly),
            360..=370 => Some(Period::Annual),
            _ => None,
        }
    }
}

/// `Plus (Monthly)` → (`Plus`, Monthly).
fn period_suffix(item: &str) -> Option<(&str, Period)> {
    let body = item.trim_end().strip_suffix(')')?;
    let open = body.rfind('(')?;
    Period::from_word(&body[open + 1..]).map(|period| (body[..open].trim_end(), period))
}

/// Apple's own services. Their rows get category `Apple Service`.
const APPLE_SERVICES: &[&str] = &[
    "Apple Arcade",
    "Apple Developer Program",
    "Apple Fitness+",
    "Apple Music",
    "Apple News+",
    "Apple One",
    "Apple TV+",
    "iCloud",
    "iCloud+",
    "iTunes Match",
];

/// One line of a receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineItem {
    /// `App Store`, `Apple TV`: the section it was listed under (itemized only).
    pub store: Option<String>,
    /// The app, show or service. `Apple TV` for a film.
    pub app: String,
    /// The product, in-app purchase or title.
    pub item: String,
    /// Product lines Apple printed between the app and the item.
    pub extra: Vec<String>,
    /// Apple's kind: `In-App Purchase`, `Movie`, `Movie Rental`, `TV Season`…
    pub kind: Option<String>,
    pub genre: Option<String>,
    pub renews: Option<NaiveDate>,
    pub device: Option<String>,
    pub content_id: Option<ContentId>,
    /// Before tax.
    pub price: Cents,
}

impl LineItem {
    /// `monthly` / `annual` from the item's text, else from the renewal gap.
    #[must_use]
    pub fn period(&self, receipt_date: NaiveDate) -> Option<Period> {
        Period::from_item(&self.item).or_else(|| {
            self.renews
                .and_then(|renews| Period::from_gap(receipt_date, renews))
        })
    }

    /// Apple's kind when given; else `Apple Service`, `Subscription` (it
    /// renews) or `Software`.
    #[must_use]
    pub fn category(&self) -> String {
        match &self.kind {
            Some(kind) => kind.clone(),
            None if APPLE_SERVICES.contains(&self.app.as_str()) => "Apple Service".to_string(),
            None if self.renews.is_some() => "Subscription".to_string(),
            None => "Software".to_string(),
        }
    }

    /// The item without its `(Monthly)` suffix, for the description.
    #[must_use]
    pub fn item_short(&self) -> &str {
        period_suffix(&self.item)
            .map(|(short, _)| short)
            .filter(|short| !short.is_empty())
            .unwrap_or(&self.item)
    }
}

/// One "Your receipt from Apple." email, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub layout: Layout,
    pub date: NaiveDate,
    pub order_id: OrderId,
    pub document_no: DocumentNo,
    pub apple_account: Option<String>,
    pub payment: Payment,
    pub currency: Currency,
    pub items: Vec<LineItem>,
    pub subtotal: Cents,
    pub tax: Cents,
    pub total: Cents,
}

impl Receipt {
    /// The checks every receipt must pass before any row is written: items
    /// add up to the subtotal, subtotal plus tax is the total, nothing is
    /// negative.
    ///
    /// # Errors
    /// The first check that failed.
    pub fn check(&self) -> Result<(), ReceiptError> {
        if self.items.is_empty() {
            return Err(ReceiptError::NoItems);
        }
        let negative = self.items.iter().any(|item| item.price < Cents::ZERO)
            || self.tax < Cents::ZERO
            || self.total < Cents::ZERO;
        if negative {
            return Err(ReceiptError::Unsupported(
                "a negative amount (refund or credit)".to_string(),
            ));
        }
        let items: Cents = self.items.iter().map(|item| item.price).sum();
        if items != self.subtotal {
            return Err(ReceiptError::ItemsNotSubtotal {
                items,
                subtotal: self.subtotal,
            });
        }
        if self.subtotal + self.tax != self.total {
            return Err(ReceiptError::TotalMismatch {
                subtotal: self.subtotal,
                tax: self.tax,
                total: self.total,
            });
        }
        if self.subtotal.is_zero() && !self.tax.is_zero() {
            return Err(ReceiptError::Unsupported(
                "tax on a zero subtotal".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(text: &str) -> Option<i64> {
        Money::parse(text).map(|money| {
            assert_eq!(money.currency.as_str(), "USD");
            money.cents.0
        })
    }

    #[test]
    fn money_parses_apples_forms() {
        assert_eq!(usd("$19.99"), Some(1999));
        assert_eq!(usd(" $29.95 "), Some(2995));
        assert_eq!(usd("$1,234.50"), Some(123_450));
        assert_eq!(usd("$0.00"), Some(0));
        assert_eq!(usd("$5"), Some(500));
        assert_eq!(usd("-$1.00"), Some(-100));
        assert_eq!(usd("$1.5"), None);
        assert_eq!(usd("19.99"), None, "no symbol, no currency");
        assert_eq!(usd("$"), None);
        assert_eq!(usd("Free"), None);
        assert_eq!(
            Money::parse("€4.99").map(|m| m.currency),
            Some(Currency("EUR".to_string()))
        );
    }

    #[test]
    fn cents_display_as_plain_decimals() {
        assert_eq!(Cents(1557).to_string(), "15.57");
        assert_eq!(Cents(5).to_string(), "0.05");
        assert_eq!(Cents(-105).to_string(), "-1.05");
        assert_eq!(Cents(0).to_string(), "0.00");
    }

    #[test]
    fn ids_are_validated() {
        assert!(OrderId::new("MABC123XYZ").is_some());
        assert!(OrderId::new("mabc123").is_none());
        assert!(OrderId::new("M1").is_none());
        assert!(DocumentNo::new("100000000001").is_some());
        assert!(DocumentNo::new("10-1").is_none());
        assert!(ContentId::new("").is_none());
    }

    #[test]
    fn periods_come_from_suffix_word_or_gap() {
        assert_eq!(Period::from_item("Plus (Monthly)"), Some(Period::Monthly));
        assert_eq!(Period::from_item("Lite (Yearly)"), Some(Period::Annual));
        assert_eq!(Period::from_item("Pro (Annual)"), Some(Period::Annual));
        assert_eq!(Period::from_item("Annual"), Some(Period::Annual));
        assert_eq!(Period::from_item("Monthly"), Some(Period::Monthly));
        assert_eq!(Period::from_item("Gem Deal (30d)"), None);
        assert_eq!(Period::from_item("Gem Pack 2"), None);
        let day = |m, d| NaiveDate::from_ymd_opt(2026, m, d).expect("date");
        assert_eq!(
            Period::from_gap(day(1, 15), day(2, 14)),
            Some(Period::Monthly)
        );
        assert_eq!(Period::from_gap(day(1, 15), day(1, 20)), None);
    }

    fn item(app: &str, item: &str) -> LineItem {
        LineItem {
            store: None,
            app: app.to_string(),
            item: item.to_string(),
            extra: vec![],
            kind: None,
            genre: None,
            renews: None,
            device: None,
            content_id: None,
            price: Cents(100),
        }
    }

    #[test]
    fn short_items_drop_only_a_period_suffix() {
        assert_eq!(item("A", "Plus (Monthly)").item_short(), "Plus");
        assert_eq!(item("A", "Monthly (Monthly)").item_short(), "Monthly");
        assert_eq!(item("A", "Monthly").item_short(), "Monthly");
        assert_eq!(item("A", "Deal (30d)").item_short(), "Deal (30d)");
        assert_eq!(item("A", "(Monthly)").item_short(), "(Monthly)");
    }

    #[test]
    fn categories_prefer_apples_kind() {
        let iap = LineItem {
            kind: Some("In-App Purchase".to_string()),
            ..item("Game", "Gems")
        };
        assert_eq!(iap.category(), "In-App Purchase");
        assert_eq!(
            item("iCloud", "iCloud+ with 2 TB").category(),
            "Apple Service"
        );
        let sub = LineItem {
            renews: NaiveDate::from_ymd_opt(2027, 1, 1),
            ..item("Notes", "Pro")
        };
        assert_eq!(sub.category(), "Subscription");
        assert_eq!(item("Notes", "Pro").category(), "Software");
    }
}
