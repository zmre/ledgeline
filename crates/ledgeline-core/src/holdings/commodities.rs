//! Currency-vs-stock classification — a journal-aware refinement of
//! `web/src/lib/holdings/commodities.ts`.
//!
//! A "stock" is any commodity that is neither a currency nor a counting unit.
//! Everything else (`AAPL`, `VTI`, `GLD`, …) is a stock the holdings engine
//! tracks with an average-cost pool.
//!
//! # Why the journal has a say
//!
//! Three-letter ISO-4217 codes collide with tickers: `BND` is the Brunei dollar
//! and Vanguard's bond ETF, `ALL` the Albanian lek and Allstate. A fixed list
//! alone would treat a BND holding as cash and drop it from the portfolio. So an
//! ISO code is a currency only when the journal USES it as money — see
//! [`Currencies`]. The glyphs (`$`, `€`, `₹`, `US$`, …) name nothing else and
//! are always currencies, and so is the empty commodity of bare-number amounts
//! (`2,500.00` with no symbol): books written that way keep their money in it.
//!
//! # Counting units
//!
//! A commodity the journal only ever COUNTS with is not something anybody owns
//! — see [`counting_units`]. It is never a security, and every holdings
//! question skips it ([`Currencies::is_security`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::model::{Commodity, PostingType, Transaction};
use crate::reports::{AccountType, resolve_account_type};

/// Which commodities one journal treats as currency.
///
/// An ISO-4217 code counts when the journal uses it as money somewhere: as the
/// commodity of a cost (`@ 5 CHF`), or posted to an account that holds or moves
/// money — a cash, liability, revenue or expense account. A code that only ever
/// sits in a non-cash asset account and is priced there (`10 BND @ $72` in
/// `assets:broker`) is a security. Matching is case-sensitive (`"usd"` is a
/// stock), as in `commodities.ts`.
///
/// It also carries the journal's [`counting_units`], because it is the one
/// classification every holdings pass already builds from the same
/// transactions: the Stocks engine, its pre-passes (`held_symbols`,
/// `stock_order`, `stock_accounts`, `last_held_dates`, …) and the Other tab
/// all ask it whether a commodity is a stock, so answering "no" for a counter
/// here is what keeps one out of every one of them.
#[derive(Debug, Clone, Default)]
pub struct Currencies {
    /// The ISO codes the journal was seen using as money.
    money: HashSet<String>,
    /// The journal's [`counting_units`], by symbol.
    counting: HashSet<String>,
}

impl Currencies {
    /// Scan `txns` for money evidence, resolving each account's type with
    /// `account_type` (declared, else inferred from its name).
    #[must_use]
    pub fn from_journal(
        txns: &[Transaction],
        account_type: impl Fn(&str) -> Option<AccountType>,
    ) -> Self {
        let mut moves_money: HashMap<&str, bool> = HashMap::new();
        let mut money = HashSet::new();
        for posting in txns.iter().flat_map(|txn| &txn.postings) {
            let account = posting.account.0.as_str();
            let money_account = *moves_money.entry(account).or_insert_with(|| {
                matches!(
                    account_type(account),
                    Some(
                        AccountType::Cash
                            | AccountType::Liability
                            | AccountType::Revenue
                            | AccountType::Gain
                            | AccountType::Expense
                    )
                )
            });
            for amount in &posting.amounts {
                let costed = amount.effective_cost().map(|cost| &cost.amount.commodity.0);
                for code in costed
                    .into_iter()
                    .chain(money_account.then_some(&amount.commodity.0))
                {
                    if is_iso_code(code) && !money.contains(code) {
                        money.insert(code.clone());
                    }
                }
            }
        }
        Self {
            money,
            counting: counting_units(txns)
                .into_iter()
                .map(|commodity| commodity.0)
                .collect(),
        }
    }

    /// [`Self::from_journal`] with types resolved against `declared`.
    #[must_use]
    pub fn from_declared(txns: &[Transaction], declared: &BTreeMap<String, AccountType>) -> Self {
        Self::from_journal(txns, |account| resolve_account_type(account, declared))
    }

    /// True when `commodity` is a currency in this journal: a currency glyph,
    /// the empty (bare-number) commodity, or an ISO-4217 code the journal uses
    /// as money.
    #[must_use]
    pub fn is_currency(&self, commodity: &str) -> bool {
        commodity.is_empty()
            || is_glyph(commodity)
            || (is_iso_code(commodity) && self.money.contains(commodity))
    }

    /// True when `commodity` is one of the journal's [`counting_units`].
    #[must_use]
    pub fn is_counting_unit(&self, commodity: &str) -> bool {
        self.counting.contains(commodity)
    }

    /// True when `commodity` is a security the holdings engine tracks: neither
    /// a currency nor a counting unit.
    #[must_use]
    pub fn is_security(&self, commodity: &str) -> bool {
        !self.is_currency(commodity) && !self.is_counting_unit(commodity)
    }

    /// `txns` with every counting-unit amount removed, and with it each
    /// posting that carried nothing else.
    ///
    /// For the passes that sum whole account balances (`account_totals`)
    /// rather than ask about one commodity at a time — the Other tab — so a
    /// counter cannot reach a balance there. Borrowed, at no cost, when the
    /// journal has no counting units, which is every money-only book.
    #[must_use]
    pub fn without_counting_units<'t>(&self, txns: &'t [Transaction]) -> Cow<'t, [Transaction]> {
        if self.counting.is_empty() {
            return Cow::Borrowed(txns);
        }
        Cow::Owned(
            txns.iter()
                .map(|txn| {
                    let mut txn = txn.clone();
                    txn.postings.retain_mut(|posting| {
                        let had_amounts = !posting.amounts.is_empty();
                        posting
                            .amounts
                            .retain(|amount| !self.is_counting_unit(&amount.commodity.0));
                        !had_amounts || !posting.amounts.is_empty()
                    });
                    txn
                })
                .collect(),
        )
    }
}

/// The journal's counting units: every commodity that appears ONLY in
/// unbalanced virtual postings, `(account)`, and nowhere else.
///
/// An unbalanced virtual posting moves nothing from anywhere. `(fitness:runs)
/// 5 km`, `(github:stars) 1 star`, hledger's own version-control-stats recipe
/// and a timedot log all write one: a tally, not a thing owned. A commodity
/// that never appears in any other kind of posting is therefore a unit being
/// counted, and the holdings engine must not report it as an unpriced,
/// basis-less security — a stats journal of a few thousand such postings
/// otherwise reads as a few thousand problems and a list of "tickers" (`star`,
/// `line`) for the price updater to look up.
///
/// The test is structural, never by name: the commodity's every use — the
/// amount itself, its cost, a balance assertion — must sit on a
/// [`PostingType::Virtual`] posting. One regular posting, or one
/// balanced-virtual `[account]` posting (which does balance, against its
/// siblings), anywhere in the journal makes it an ordinary commodity again, so
/// a ticker bought for real and also tallied somewhere keeps every warning it
/// would otherwise raise.
#[must_use]
pub fn counting_units(txns: &[Transaction]) -> BTreeSet<Commodity> {
    let mut only_virtual: HashMap<&str, bool> = HashMap::new();
    for posting in txns.iter().flat_map(|txn| &txn.postings) {
        let counter = posting.ptype == PostingType::Virtual;
        let mentioned = posting
            .amounts
            .iter()
            .flat_map(|amount| {
                std::iter::once(&amount.commodity)
                    .chain(amount.effective_cost().map(|cost| &cost.amount.commodity))
            })
            .chain(
                posting
                    .balance_assertion
                    .as_ref()
                    .map(|assertion| &assertion.amount.commodity),
            );
        for commodity in mentioned {
            only_virtual
                .entry(commodity.0.as_str())
                .and_modify(|only| *only &= counter)
                .or_insert(counter);
        }
    }
    only_virtual
        .into_iter()
        .filter(|&(_, only)| only)
        .map(|(commodity, _)| Commodity(commodity.to_string()))
        .collect()
}

/// True for the spellings of the US dollar a journal may use: a quote in USD
/// needs no conversion into any of them.
#[must_use]
pub fn is_us_dollar(commodity: &str) -> bool {
    matches!(commodity, "$" | "USD" | "US$")
}

/// The ISO-4217 code a currency commodity stands for by Ledgeline's built-in
/// table, when it can only mean one: `$`/`US$` → `USD`, `€` → `EUR`, `₹` →
/// `INR`, the prefixed dollars (`C$` → `CAD`, `R$` → `BRL`, …), and an active
/// ISO code as itself. `None` for anything else, including the glyphs that
/// name several currencies (`¥`, `kr`, `₨`).
///
/// A coin is looked up on Yahoo as `<SYMBOL>-<this>`. A `$` is taken
/// as the US dollar, as everywhere else in the holdings engine
/// ([`is_us_dollar`]).
#[must_use]
pub fn currency_iso_code(commodity: &str) -> Option<&str> {
    match glyph(commodity) {
        Some(iso) => iso,
        None => is_iso_code(commodity).then_some(commodity),
    }
}

/// The currency glyphs Ledgeline knows. `Some(Some(code))` for a glyph that
/// stands for one currency, `Some(None)` for one that is money but names
/// several (`¥` is the yen and the yuan, `kr` four crowns, `₨` five rupees),
/// and `None` for anything that is not a currency glyph at all.
///
/// A glyph is always money, however the journal uses it: none of these is a
/// ticker. Bare `R` (the rand, and also Ryder System's ticker) and `RM` (the
/// ringgit, and Regional Management's) are left out for that reason.
fn glyph(commodity: &str) -> Option<Option<&'static str>> {
    Some(match commodity {
        "$" | "US$" => Some("USD"),
        "€" => Some("EUR"),
        "£" => Some("GBP"),
        "C$" | "CA$" => Some("CAD"),
        "A$" | "AU$" => Some("AUD"),
        "HK$" => Some("HKD"),
        "NZ$" => Some("NZD"),
        "S$" => Some("SGD"),
        "NT$" => Some("TWD"),
        "MX$" => Some("MXN"),
        "R$" => Some("BRL"),
        "₹" => Some("INR"),
        "₩" => Some("KRW"),
        "₽" => Some("RUB"),
        "₺" => Some("TRY"),
        "₪" => Some("ILS"),
        "฿" => Some("THB"),
        "₱" => Some("PHP"),
        "₫" => Some("VND"),
        "₴" => Some("UAH"),
        "₦" => Some("NGN"),
        "₸" => Some("KZT"),
        "₼" => Some("AZN"),
        "₾" => Some("GEL"),
        "₮" => Some("MNT"),
        "₭" => Some("LAK"),
        "₲" => Some("PYG"),
        "₵" => Some("GHS"),
        "৳" => Some("BDT"),
        "៛" => Some("KHR"),
        "円" => Some("JPY"),
        "zł" => Some("PLN"),
        "Kč" => Some("CZK"),
        "Ft" => Some("HUF"),
        "Rp" => Some("IDR"),
        "¥" | "￥" | "kr" | "₨" => None,
        _ => return None,
    })
}

/// The currency glyphs hledger journals commonly use ([`glyph`]).
fn is_glyph(commodity: &str) -> bool {
    glyph(commodity).is_some()
}

/// An active ISO-4217 alphabetic code.
///
/// Every code is three ASCII capitals, so anything else is rejected before the
/// table: the table is a chain of string comparisons, and this runs for every
/// amount in the journal, most of them `$`.
fn is_iso_code(commodity: &str) -> bool {
    commodity.len() == 3
        && matches!(
            commodity,
            "AED"
                | "AFN"
                | "ALL"
                | "AMD"
                | "ANG"
                | "AOA"
                | "ARS"
                | "AUD"
                | "AWG"
                | "AZN"
                | "BAM"
                | "BBD"
                | "BDT"
                | "BGN"
                | "BHD"
                | "BIF"
                | "BMD"
                | "BND"
                | "BOB"
                | "BRL"
                | "BSD"
                | "BTN"
                | "BWP"
                | "BYN"
                | "BZD"
                | "CAD"
                | "CDF"
                | "CHF"
                | "CLP"
                | "CNY"
                | "COP"
                | "CRC"
                | "CUP"
                | "CVE"
                | "CZK"
                | "DJF"
                | "DKK"
                | "DOP"
                | "DZD"
                | "EGP"
                | "ERN"
                | "ETB"
                | "EUR"
                | "FJD"
                | "FKP"
                | "GBP"
                | "GEL"
                | "GHS"
                | "GIP"
                | "GMD"
                | "GNF"
                | "GTQ"
                | "GYD"
                | "HKD"
                | "HNL"
                | "HTG"
                | "HUF"
                | "IDR"
                | "ILS"
                | "INR"
                | "IQD"
                | "IRR"
                | "ISK"
                | "JMD"
                | "JOD"
                | "JPY"
                | "KES"
                | "KGS"
                | "KHR"
                | "KMF"
                | "KPW"
                | "KRW"
                | "KWD"
                | "KYD"
                | "KZT"
                | "LAK"
                | "LBP"
                | "LKR"
                | "LRD"
                | "LSL"
                | "LYD"
                | "MAD"
                | "MDL"
                | "MGA"
                | "MKD"
                | "MMK"
                | "MNT"
                | "MOP"
                | "MRU"
                | "MUR"
                | "MVR"
                | "MWK"
                | "MXN"
                | "MYR"
                | "MZN"
                | "NAD"
                | "NGN"
                | "NIO"
                | "NOK"
                | "NPR"
                | "NZD"
                | "OMR"
                | "PAB"
                | "PEN"
                | "PGK"
                | "PHP"
                | "PKR"
                | "PLN"
                | "PYG"
                | "QAR"
                | "RON"
                | "RSD"
                | "RUB"
                | "RWF"
                | "SAR"
                | "SBD"
                | "SCR"
                | "SDG"
                | "SEK"
                | "SGD"
                | "SHP"
                | "SLE"
                | "SOS"
                | "SRD"
                | "SSP"
                | "STN"
                | "SVC"
                | "SYP"
                | "SZL"
                | "THB"
                | "TJS"
                | "TMT"
                | "TND"
                | "TOP"
                | "TRY"
                | "TTD"
                | "TWD"
                | "TZS"
                | "UAH"
                | "UGX"
                | "USD"
                | "UYU"
                | "UZS"
                | "VED"
                | "VES"
                | "VND"
                | "VUV"
                | "WST"
                | "XAF"
                | "XCD"
                | "XCG"
                | "XDR"
                | "XOF"
                | "XPF"
                | "YER"
                | "ZAR"
                | "ZMW"
                | "ZWG"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdings::test_helpers::{amt, buy, posting, txn, usd, with_cost};

    fn currencies(txns: &[Transaction]) -> Currencies {
        Currencies::from_declared(txns, &BTreeMap::new())
    }

    #[test]
    fn a_currency_maps_to_its_iso_code_only_when_unambiguous() {
        for (commodity, iso) in [
            ("$", "USD"),
            ("US$", "USD"),
            ("USD", "USD"),
            ("€", "EUR"),
            ("£", "GBP"),
            ("C$", "CAD"),
            ("CA$", "CAD"),
            ("NT$", "TWD"),
            ("R$", "BRL"),
            ("₹", "INR"),
            ("₩", "KRW"),
            ("₽", "RUB"),
            ("₺", "TRY"),
            ("₪", "ILS"),
            ("฿", "THB"),
            ("₱", "PHP"),
            ("₫", "VND"),
            ("₴", "UAH"),
            ("₦", "NGN"),
            ("zł", "PLN"),
            ("円", "JPY"),
            ("CHF", "CHF"),
            ("INR", "INR"),
        ] {
            assert_eq!(currency_iso_code(commodity), Some(iso), "{commodity}");
        }
        for commodity in ["¥", "￥", "kr", "₨", "R", "RM", "BTC", "USDT", "VTI", ""] {
            assert_eq!(currency_iso_code(commodity), None, "{commodity}");
        }
    }

    #[test]
    fn glyphs_are_always_currencies() {
        let none = Currencies::default();
        for commodity in [
            "$", "€", "£", "¥", "US$", "C$", "A$", "HK$", "NZ$", "S$", "₹", "₩", "₽", "₺", "₪", "฿",
            "₱", "₫", "₴", "₦", "R$", "zł", "kr", "₨", "￥",
        ] {
            assert!(
                none.is_currency(commodity),
                "{commodity} should be a currency"
            );
        }
        // A bare `R` is the rand and Ryder System's ticker: not a glyph.
        assert!(!none.is_currency("R"));
        assert!(!none.is_currency("RM"));
    }

    #[test]
    fn an_iso_code_the_journal_spends_or_banks_is_a_currency() {
        let txns = vec![
            txn(
                1,
                "2026-01-02",
                vec![
                    posting("expenses:travel", vec![amt("EUR", 5000, 2)], &[]),
                    posting("assets:bank:checking", vec![usd(-5500)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-01-03",
                vec![
                    posting("assets:bank:wise:gbp", vec![amt("GBP", 100, 0)], &[]),
                    posting("equity:conversion", vec![amt("GBP", -100, 0)], &[]),
                ],
                &[],
            ),
            txn(
                3,
                "2026-01-04",
                vec![
                    // Paid for in francs: the cost commodity is money.
                    posting(
                        "assets:broker:nesn",
                        vec![with_cost(amt("NESN", 1, 0), 10_000, true, "CHF")],
                        &[],
                    ),
                    posting("equity:opening", vec![amt("CHF", -100, 0)], &[]),
                ],
                &[],
            ),
        ];
        let known = currencies(&txns);
        for code in ["EUR", "GBP", "CHF"] {
            assert!(known.is_currency(code), "{code} is used as money");
        }
        for commodity in ["AAPL", "VTI", "GLD", "BRK.B", "usd", "eur", "ZZZ", "NESN"] {
            assert!(!known.is_currency(commodity), "{commodity} is a stock");
        }
    }

    /// `BND` is both the Brunei dollar and Vanguard's bond ETF. Bought and held
    /// in a brokerage account, it is the fund.
    #[test]
    fn an_iso_code_only_ever_held_and_priced_is_a_security() {
        let txns = vec![txn(
            1,
            "2026-01-05",
            vec![
                buy("assets:broker:bnd", "BND", 10, 7200, true),
                posting("assets:broker:cash", vec![usd(-72_000)], &[]),
            ],
            &[],
        )];
        let known = currencies(&txns);
        assert!(!known.is_currency("BND"));
        assert!(known.is_currency("$"));
        // The same code banked in a cash account is money.
        let banked = vec![txn(
            1,
            "2026-01-05",
            vec![
                posting("assets:bank:brunei", vec![amt("BND", 100, 0)], &[]),
                posting("income:salary", vec![amt("BND", -100, 0)], &[]),
            ],
            &[],
        )];
        assert!(currencies(&banked).is_currency("BND"));
    }

    /// Bare-number amounts are money wherever they sit, like a glyph: a book
    /// written in them has no holdings to price.
    #[test]
    fn the_empty_commodity_is_always_money() {
        assert!(Currencies::default().is_currency(""));
    }
}
