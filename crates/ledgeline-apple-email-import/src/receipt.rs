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
    /// The code for a symbol Apple prints beside an amount, with no
    /// storefront known.
    ///
    /// `€`, `£`, the prefixed dollars (`HK$`, `NT$`, `S$`, …), the other
    /// single-currency glyphs (`₹`, `₩`, …) and an ISO code printed as itself
    /// (`USD 5.99` on storefronts that bill in dollars) are each one currency.
    /// `$` and `¥` are not: `$` is also the Canadian, Australian, New
    /// Zealand, Mexican, Chilean, Colombian and Taiwan dollar or peso, and
    /// `¥` is also the Chinese yuan. With no storefront they read as USD and
    /// JPY; [`Symbols`] says otherwise for one account or one receipt.
    #[must_use]
    pub fn from_symbol(symbol: &str) -> Option<Currency> {
        let code = match symbol {
            "$" | "US$" => "USD",
            "£" => "GBP",
            "€" => "EUR",
            "¥" | "￥" => "JPY",
            "C$" | "CA$" => "CAD",
            "A$" | "AU$" => "AUD",
            "NZ$" => "NZD",
            "HK$" => "HKD",
            "S$" | "SG$" => "SGD",
            "NT$" => "TWD",
            "MX$" => "MXN",
            "R$" => "BRL",
            "S/" => "PEN",
            "₹" => "INR",
            "₩" => "KRW",
            "₺" => "TRY",
            "₪" => "ILS",
            "₱" => "PHP",
            "฿" => "THB",
            "₫" => "VND",
            "zł" => "PLN",
            code => return Currency::from_code(code).ok(),
        };
        Some(Currency(code.to_string()))
    }

    /// A currency code as a user typed it: exactly three uppercase ASCII
    /// letters (`CAD`, `AUD`, `CNY`).
    ///
    /// # Errors
    /// A message naming what was wrong, for a CLI or config error.
    pub fn from_code(code: &str) -> Result<Currency, String> {
        if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) {
            Ok(Currency(code.to_string()))
        } else {
            Err(format!(
                "{code:?} is not a currency code; use three capital letters, such as CAD"
            ))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The symbols several currencies print the same way. Which one a receipt
/// means depends on the storefront the Apple account buys from.
pub const AMBIGUOUS_SYMBOLS: [&str; 2] = ["$", "¥"];

/// The storefronts whose receipts may print a bare `$` or `¥`, by country
/// (ISO 3166 two- and three-letter codes), with the currency that symbol is
/// there. A storefront that isn't listed reads them by the defaults.
const STOREFRONTS: [(&str, &str, &str, &str); 12] = [
    ("US", "USA", "$", "USD"),
    ("CA", "CAN", "$", "CAD"),
    ("AU", "AUS", "$", "AUD"),
    ("NZ", "NZL", "$", "NZD"),
    ("MX", "MEX", "$", "MXN"),
    ("CL", "CHL", "$", "CLP"),
    ("CO", "COL", "$", "COP"),
    ("TW", "TWN", "$", "TWD"),
    ("SG", "SGP", "$", "SGD"),
    ("HK", "HKG", "$", "HKD"),
    ("JP", "JPN", "¥", "JPY"),
    ("CN", "CHN", "¥", "CNY"),
];

/// The country of the App Store storefront a receipt came from: an ISO 3166
/// two-letter code, upper case (`US`, `CA`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Country(String);

impl Country {
    /// Two ASCII letters, in any case.
    #[must_use]
    pub fn new(code: &str) -> Option<Country> {
        let code = code.trim();
        (code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()))
            .then(|| Country(code.to_ascii_uppercase()))
    }

    /// A three-letter code (`USA`), as some Apple links spell the
    /// storefront. Only the storefronts in [`STOREFRONTS`] are known: no
    /// other one changes what a symbol means.
    #[must_use]
    pub fn from_alpha3(code: &str) -> Option<Country> {
        let code = code.trim();
        STOREFRONTS
            .iter()
            .find(|(_, alpha3, _, _)| alpha3.eq_ignore_ascii_case(code))
            .and_then(|(alpha2, _, _, _)| Country::new(alpha2))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What an ambiguous `symbol` means on this storefront: `$` in Canada is
    /// CAD, `¥` in China is CNY. `None` when the storefront isn't one that
    /// prints `symbol` bare.
    #[must_use]
    pub fn currency_of(&self, symbol: &str) -> Option<Currency> {
        let symbol = if symbol == "￥" { "¥" } else { symbol };
        STOREFRONTS
            .iter()
            .find(|(alpha2, _, printed, _)| *alpha2 == self.0 && *printed == symbol)
            .map(|(_, _, _, code)| Currency((*code).to_string()))
    }
}

impl fmt::Display for Country {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How to read currency symbols for one Apple account, or one receipt.
///
/// The default reads them as [`Currency::from_symbol`] does. With a storefront
/// currency, every symbol in [`AMBIGUOUS_SYMBOLS`] means that currency
/// instead: an account buys from one storefront, so its `$` is all one
/// dollar. Without one, the receipt's own storefront country decides, when it
/// names one ([`Symbols::in_country`]). `€` and `£` are never overridden.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Symbols {
    storefront: Option<Currency>,
    country: Option<Country>,
}

impl Symbols {
    /// Read ambiguous symbols as `storefront`, or by the defaults when `None`.
    #[must_use]
    pub fn storefront(storefront: Option<Currency>) -> Symbols {
        Symbols {
            storefront,
            country: None,
        }
    }

    /// These symbols on one receipt from `country`'s storefront. A storefront
    /// currency, when set, still wins: it is the user's word for the account.
    #[must_use]
    pub fn in_country(&self, country: Option<Country>) -> Symbols {
        Symbols {
            storefront: self.storefront.clone(),
            country,
        }
    }

    /// Whether a storefront currency was given, so no symbol is read by
    /// default.
    #[must_use]
    pub fn is_explicit(&self) -> bool {
        self.storefront.is_some()
    }

    /// The currency `symbol` means here.
    #[must_use]
    pub fn currency_of(&self, symbol: &str) -> Option<Currency> {
        let ambiguous = AMBIGUOUS_SYMBOLS.contains(&symbol) || symbol == "￥";
        if !ambiguous {
            return Currency::from_symbol(symbol);
        }
        self.storefront
            .clone()
            .or_else(|| {
                self.country
                    .as_ref()
                    .and_then(|country| country.currency_of(symbol))
            })
            .or_else(|| Currency::from_symbol(symbol))
    }
}

/// Money as printed on the receipt: a currency and an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Money {
    pub currency: Currency,
    pub cents: Cents,
}

impl Money {
    /// `$1,234.56` → USD 123456; `€ 4,99` and `4,99 €` → EUR 499. The symbol
    /// may come before or after the number, and a leading `-` is accepted so
    /// a credit is reported as negative rather than misread.
    ///
    /// Apple writes money in the storefront's locale, and one currency has
    /// several (`€4.99` in Ireland, `€ 4,99` in the Netherlands, `4,99 €` in
    /// Germany), so the decimal mark is read from the number itself: the last
    /// `.` or `,` with exactly two digits after it. Every other separator
    /// (`.`, `,`, a space) must group the whole part in threes. Anything else
    /// is refused: `€ 4,99` used to read as 499.00 EUR and pass every check.
    #[must_use]
    pub fn parse(text: &str) -> Option<Money> {
        Money::parse_in(text, &Symbols::default())
    }

    /// [`Money::parse`], reading the symbol as `symbols` says.
    #[must_use]
    pub fn parse_in(text: &str, symbols: &Symbols) -> Option<Money> {
        let text = text.trim();
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, text),
        };
        let digits_at = text.find(|c: char| c.is_ascii_digit())?;
        let digits_end = text.rfind(|c: char| c.is_ascii_digit()).map(|at| at + 1)?;
        let (before, after) = (text[..digits_at].trim(), text[digits_end..].trim());
        let currency = match (before.is_empty(), after.is_empty()) {
            (false, true) => symbols.currency_of(before)?,
            (true, false) => symbols.currency_of(after)?,
            _ => return None,
        };
        let cents = cents_of(&text[digits_at..digits_end])?;
        Some(Money {
            currency,
            cents: Cents(if negative { -cents } else { cents }),
        })
    }
}

/// A receipt number in either locale's marks, in cents: `1,234.50`,
/// `1.234,50`, `1 234,50`, `4,99`, `5`, `1,234`.
fn cents_of(number: &str) -> Option<i64> {
    let is_separator = |c: char| matches!(c, '.' | ',' | ' ' | '\u{a0}' | '\u{202f}');
    let (whole, frac, mark) = match number.rfind(['.', ',']) {
        Some(at) if number.len() - at - 1 == 2 => (
            &number[..at],
            &number[at + 1..],
            number[at..].chars().next(),
        ),
        _ => (number, "00", None),
    };
    if whole.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut separators = whole.chars().filter(|c| is_separator(*c));
    if let Some(group) = separators.next() {
        let first = whole.split(group).next()?;
        if Some(group) == mark
            || separators.any(|c| c != group)
            || !(1..=3).contains(&first.len())
            || whole.split(group).skip(1).any(|g| g.len() != 3)
        {
            return None;
        }
    }
    let digits: String = whole.chars().filter(|c| !is_separator(*c)).collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<i64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(frac.parse::<i64>().ok()?)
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
    /// The storefront country the receipt names, when what it names agrees
    /// (see [`crate::parse`]). `None` for a receipt that names none.
    pub storefront: Option<Country>,
    pub items: Vec<LineItem>,
    pub subtotal: Cents,
    pub tax: Cents,
    pub total: Cents,
}

impl Receipt {
    /// Whether this receipt's currency may be only the default reading of
    /// `$` or `¥`: no storefront currency was set, the receipt named no
    /// storefront, and it came out as USD or JPY. Worth a note: a `$` from a
    /// Canadian storefront without its markers would read as USD.
    #[must_use]
    pub fn currency_is_assumed(&self, symbols: &Symbols) -> bool {
        !symbols.is_explicit()
            && self.storefront.is_none()
            && matches!(self.currency.as_str(), "USD" | "JPY")
    }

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

    #[test]
    fn ambiguous_symbols_default_to_usd_and_jpy() {
        let currency = |text: &str| Money::parse(text).map(|m| m.currency.0);
        assert_eq!(currency("$4.99").as_deref(), Some("USD"));
        assert_eq!(currency("¥480").as_deref(), Some("JPY"));
        assert_eq!(AMBIGUOUS_SYMBOLS, ["$", "¥"]);
    }

    #[test]
    fn a_storefront_currency_decides_what_an_ambiguous_symbol_means() {
        let cad = Symbols::storefront(Some(Currency("CAD".to_string())));
        let parse = |text: &str| Money::parse_in(text, &cad).map(|m| (m.currency.0, m.cents));
        assert_eq!(parse("$4.99"), Some(("CAD".to_string(), Cents(499))));
        assert_eq!(
            parse("-$1,234.50"),
            Some(("CAD".to_string(), Cents(-123_450)))
        );
        let cny = Symbols::storefront(Some(Currency("CNY".to_string())));
        assert_eq!(
            Money::parse_in("¥12.00", &cny)
                .map(|m| m.currency.0)
                .as_deref(),
            Some("CNY")
        );
    }

    #[test]
    fn a_storefront_currency_never_changes_euro_or_pound() {
        let cad = Symbols::storefront(Some(Currency("CAD".to_string())));
        assert_eq!(
            Money::parse_in("€ 4,99", &cad)
                .map(|m| m.currency.0)
                .as_deref(),
            Some("EUR")
        );
        assert_eq!(
            Money::parse_in("£0.99", &cad)
                .map(|m| m.currency.0)
                .as_deref(),
            Some("GBP")
        );
        assert_eq!(
            Money::parse_in("4.99", &cad),
            None,
            "still no symbol, no currency"
        );
    }

    #[test]
    fn prefixed_symbols_glyphs_and_printed_codes_are_one_currency_each() {
        let read = |text: &str| Money::parse(text).map(|m| (m.currency.0, m.cents.0));
        assert_eq!(read("HK$ 48.00"), Some(("HKD".to_string(), 4800)));
        assert_eq!(read("S$ 8.98"), Some(("SGD".to_string(), 898)));
        assert_eq!(read("NT$190.00"), Some(("TWD".to_string(), 19000)));
        assert_eq!(read("R$ 5,90"), Some(("BRL".to_string(), 590)));
        assert_eq!(read("USD 5.99"), Some(("USD".to_string(), 599)));
        assert_eq!(read("5.99 CAD"), Some(("CAD".to_string(), 599)));
        assert_eq!(read("₹99.00"), Some(("INR".to_string(), 9900)));
        assert_eq!(read("￥1,000"), Some(("JPY".to_string(), 100_000)));
        assert_eq!(read("Usd 5.99"), None, "a code is three capitals");
    }

    #[test]
    fn a_storefront_country_decides_an_ambiguous_symbol() {
        let in_country = |code: &str| Symbols::default().in_country(Country::new(code));
        let read =
            |text: &str, symbols: &Symbols| Money::parse_in(text, symbols).map(|m| m.currency.0);
        assert_eq!(read("$4.99", &in_country("ca")).as_deref(), Some("CAD"));
        assert_eq!(read("$129.00", &in_country("MX")).as_deref(), Some("MXN"));
        assert_eq!(read("¥38.00", &in_country("CN")).as_deref(), Some("CNY"));
        assert_eq!(read("￥38.00", &in_country("CN")).as_deref(), Some("CNY"));
        assert_eq!(read("¥600", &in_country("JP")).as_deref(), Some("JPY"));
        // A storefront that doesn't print the symbol bare leaves the default.
        assert_eq!(read("$4.99", &in_country("FR")).as_deref(), Some("USD"));
        assert_eq!(read("¥600", &in_country("CA")).as_deref(), Some("JPY"));
        // Never `€` or `£`.
        assert_eq!(read("€4.99", &in_country("CA")).as_deref(), Some("EUR"));
        // A set storefront currency is the user's word and wins.
        let aud =
            Symbols::storefront(Some(Currency("AUD".to_string()))).in_country(Country::new("CA"));
        assert_eq!(read("$4.99", &aud).as_deref(), Some("AUD"));
    }

    #[test]
    fn countries_are_two_letters_and_storefront_spellings_three() {
        assert_eq!(Country::new("us").map(|c| c.0), Some("US".to_string()));
        assert_eq!(Country::new("USA"), None);
        assert_eq!(Country::new("u1"), None);
        assert_eq!(
            Country::from_alpha3("NZL").map(|c| c.0),
            Some("NZ".to_string())
        );
        assert_eq!(
            Country::from_alpha3("FRA"),
            None,
            "only storefronts that print $ or ¥"
        );
    }

    #[test]
    fn currency_codes_are_three_capital_letters() {
        assert_eq!(Currency::from_code("CAD"), Ok(Currency("CAD".to_string())));
        for bad in ["cad", "Cad", "CA", "CADD", "C4D", "", "ÇAD", "$"] {
            assert!(Currency::from_code(bad).is_err(), "{bad:?}");
        }
    }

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

    fn eur(text: &str) -> Option<i64> {
        Money::parse(text).map(|money| {
            assert_eq!(money.currency.as_str(), "EUR");
            money.cents.0
        })
    }

    #[test]
    fn money_reads_each_storefronts_decimal_mark() {
        // `€ 4,99` used to read as 499.00 EUR.
        assert_eq!(eur("€ 4,99"), Some(499));
        assert_eq!(eur("€4.99"), Some(499));
        assert_eq!(eur("4,99 €"), Some(499));
        assert_eq!(eur("4,99\u{a0}€"), Some(499));
        assert_eq!(eur("1.234,56 €"), Some(123_456));
        assert_eq!(eur("1 234,56 €"), Some(123_456));
        assert_eq!(eur("€1,234.56"), Some(123_456));
        assert_eq!(eur("-€ 1,00"), Some(-100));
        assert_eq!(usd("$1,234"), Some(123_400));
        // Two digits after the last mark make it the decimal mark in any
        // currency: never a hundredfold amount.
        assert_eq!(usd("$2,99"), Some(299));
        // Ambiguous or malformed grouping is refused, never guessed.
        for text in [
            "€ 4,9",
            "€ 1.23,45",
            "€ 1,234,56",
            "€ 12,34,567.00",
            "€ 4,99 €",
            "4,99",
        ] {
            assert_eq!(Money::parse(text), None, "{text}");
        }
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
