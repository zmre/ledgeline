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
//! # Which currency a symbol is
//!
//! [`CurrencyCodes`] maps a journal's currency commodities to ISO-4217 codes
//! and back, for everything that talks to the outside world in codes: coin
//! pairs (`BTC-CAD`), fetched prices, live quotes. A `currency:` tag on the
//! commodity directive decides (`commodity $1,000.00 ; currency: CAD`), else
//! the built-in table ([`currency_iso_code`]). An untagged glyph that names
//! several currencies has no code, but money in any of them still fits it
//! ([`CurrencyCodes::fits`]): a yen close goes in a book's `¥`.
//!
//! # Counting units
//!
//! A commodity the journal only ever COUNTS with is not something anybody owns
//! — see [`counting_units`]. It is never a security, and every holdings
//! question skips it ([`Currencies::is_security`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::decimal::{Dec, DecError};
use crate::journal_meta::written_amounts;
use crate::model::{Commodity, Journal, PostingType, Transaction};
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
///
/// A symbol its `commodity` directive tags with a currency
/// (`commodity Rs ; currency: INR`) is money too, whatever it looks like
/// ([`Currencies::with_currency_tags`]): the tag says outright what a glyph
/// or an ISO code only implies.
#[derive(Debug, Clone, Default)]
pub struct Currencies {
    /// The ISO codes the journal was seen using as money.
    money: HashSet<String>,
    /// The journal's [`counting_units`], by symbol.
    counting: HashSet<String>,
    /// Symbols a `currency:` tag declares money.
    tagged: HashSet<String>,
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
            tagged: HashSet::new(),
        }
    }

    /// These currencies, plus every symbol `commodity_tags` (a journal's
    /// `Journal::commodity_tags`) gives a readable `currency:` tag:
    /// `commodity Rs ; currency: INR` makes `Rs` money, so a rupee balance
    /// written `Rs` is cash rather than an unpriced security, and no ticker
    /// called `Rs` is ever looked up. An unreadable value declares nothing
    /// ([`parse_currency_tag`]).
    #[must_use]
    pub fn with_currency_tags(
        mut self,
        commodity_tags: &[(Commodity, Vec<(String, String)>)],
    ) -> Self {
        for (commodity, tags) in commodity_tags {
            let declared = tags
                .iter()
                .any(|(key, value)| key == CURRENCY_TAG && parse_currency_tag(value).is_some());
            if declared && !self.tagged.contains(&commodity.0) {
                self.tagged.insert(commodity.0.clone());
            }
        }
        self
    }

    /// These currencies, plus every ISO code among `priced_in`, the
    /// commodities a journal's prices are written in: `P USD INR83` is an
    /// exchange rate and `P SAP 180 EUR` a quote in euros, so `INR` and `EUR`
    /// are money though no posting moves them. The converted reports read
    /// money by the same rule ([`crate::reports::ReportPrices`]), so Holdings
    /// and they agree about what a holding is quoted in and what to show it
    /// in.
    ///
    /// A price implied by a cost adds nothing: the commodity of a cost is
    /// money already ([`Self::from_journal`]).
    //
    // MERGE SEAM: `reports/conversion.rs` applies this rule inline twice
    // (`Money::among`, `ReportPrices::is_currency`); both could call this.
    #[must_use]
    pub fn with_priced_codes<'c>(
        mut self,
        priced_in: impl IntoIterator<Item = &'c Commodity>,
    ) -> Self {
        for target in priced_in {
            if is_iso_code(&target.0) && !self.money.contains(&target.0) {
                self.money.insert(target.0.clone());
            }
        }
        self
    }

    /// [`Self::from_journal`] with types resolved against `declared`.
    #[must_use]
    pub fn from_declared(txns: &[Transaction], declared: &BTreeMap<String, AccountType>) -> Self {
        Self::from_journal(txns, |account| resolve_account_type(account, declared))
    }

    /// True when `commodity` is a currency in this journal: a currency glyph,
    /// the empty (bare-number) commodity, an ISO-4217 code the journal uses
    /// as money, or a symbol a `currency:` tag declares
    /// ([`Self::with_currency_tags`]).
    #[must_use]
    pub fn is_currency(&self, commodity: &str) -> bool {
        commodity.is_empty()
            || is_glyph(commodity)
            || (is_iso_code(commodity) && self.money.contains(commodity))
            || self.tagged.contains(commodity)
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

/// The ISO-4217 code a currency commodity stands for by Ledgeline's built-in
/// table, when it can only mean one: `$`/`US$` → `USD`, `€` → `EUR`, `₹` →
/// `INR`, the prefixed dollars (`C$` → `CAD`, `R$` → `BRL`, …), and an active
/// ISO code as itself. `None` for anything else, including the glyphs that
/// name several currencies (`¥`, `kr`, `₨`).
///
/// This knows nothing of the journal. A journal's `currency:` tags override
/// it (`$` is the Canadian dollar in a book that says so), so a caller with a
/// journal at hand asks [`CurrencyCodes::iso_code`] instead.
#[must_use]
pub fn currency_iso_code(commodity: &str) -> Option<&str> {
    match glyph(commodity) {
        Some(Glyph::One(iso)) => Some(iso),
        Some(Glyph::Several(_)) => None,
        None => is_iso_code(commodity).then_some(commodity),
    }
}

/// What a currency glyph stands for ([`glyph`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    /// One currency: `€` is EUR.
    One(&'static str),
    /// Any of several, as ISO codes: `¥` is the yen or the yuan.
    Several(&'static [&'static str]),
}

/// The currency glyphs Ledgeline knows, and what each stands for: one
/// currency, or several (`¥` is the yen and the yuan, `kr` four crowns, `₨`
/// four rupees). `None` for anything that is not a currency glyph at all.
///
/// A glyph is always money, however the journal uses it: none of these is a
/// ticker. Bare `R` (the rand, and also Ryder System's ticker) and `RM` (the
/// ringgit, and Regional Management's) are left out for that reason.
fn glyph(commodity: &str) -> Option<Glyph> {
    use Glyph::{One, Several};
    Some(match commodity {
        "$" | "US$" => One("USD"),
        "€" => One("EUR"),
        "£" => One("GBP"),
        "C$" | "CA$" => One("CAD"),
        "A$" | "AU$" => One("AUD"),
        "HK$" => One("HKD"),
        "NZ$" => One("NZD"),
        "S$" => One("SGD"),
        "NT$" => One("TWD"),
        "MX$" => One("MXN"),
        "R$" => One("BRL"),
        "₹" => One("INR"),
        "₩" => One("KRW"),
        "₽" => One("RUB"),
        "₺" => One("TRY"),
        "₪" => One("ILS"),
        "฿" => One("THB"),
        "₱" => One("PHP"),
        "₫" => One("VND"),
        "₴" => One("UAH"),
        "₦" => One("NGN"),
        "₸" => One("KZT"),
        "₼" => One("AZN"),
        "₾" => One("GEL"),
        "₮" => One("MNT"),
        "₭" => One("LAK"),
        "₲" => One("PYG"),
        "₵" => One("GHS"),
        "৳" => One("BDT"),
        "៛" => One("KHR"),
        "円" => One("JPY"),
        "zł" => One("PLN"),
        "Kč" => One("CZK"),
        "Ft" => One("HUF"),
        "Rp" => One("IDR"),
        "¥" | "￥" => Several(&["JPY", "CNY"]),
        "kr" => Several(&["SEK", "NOK", "DKK", "ISK"]),
        "₨" => Several(&["PKR", "LKR", "NPR", "INR"]),
        _ => return None,
    })
}

/// The currency glyphs hledger journals commonly use ([`glyph`]).
fn is_glyph(commodity: &str) -> bool {
    glyph(commodity).is_some()
}

/// The `commodity` directive tag that says which ISO-4217 currency a symbol
/// is: `commodity $1,000.00 ; currency: CAD`. hledger ignores it.
pub const CURRENCY_TAG: &str = "currency";

/// A `currency:` tag's value as a code: three ASCII letters in any case, the
/// whitespace around them trimmed, in capitals (`cad` is `CAD`). `None` for
/// anything else, which Ledgeline ignores ([`currency_tag_problem`] says so at
/// the directive).
///
/// Any three letters, not only the codes in Ledgeline's own table: a code it
/// doesn't list (a new one, or `XAU`) is still the user's to declare.
#[must_use]
pub fn parse_currency_tag(value: &str) -> Option<String> {
    let code = value.trim();
    (code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_alphabetic()))
        .then(|| code.to_ascii_uppercase())
}

/// Three ASCII capital letters: the shape of every ISO-4217 code.
fn is_code_shape(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// Why `commodity`'s `currency:` tags, read at its directive, are not taken
/// as written; `None` when they are. `earlier` is every commodity's tags
/// from the directives before this one.
///
/// A value that is not a code is ignored (an empty one says nothing and is no
/// finding), and of two codes on one directive the first counts. A later
/// directive for the same symbol naming another code replaces the earlier
/// one, as hledger lets a later declaration's tag win and
/// [`CurrencyCodes::from_tags`] reads it; that is a finding too, since one
/// symbol standing for two currencies is most likely a mistake.
pub(crate) fn currency_tag_problem(
    commodity: &Commodity,
    tags: &[(String, String)],
    earlier: &[(Commodity, Vec<(String, String)>)],
) -> Option<String> {
    let values = tags
        .iter()
        .filter(|(key, _)| key == CURRENCY_TAG)
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty());
    let shown = display_symbol(commodity);
    let mut first: Option<String> = None;
    for value in values {
        let Some(code) = parse_currency_tag(value) else {
            return Some(format!(
                "commodity {shown} has `currency: {value}`, which isn't a three-letter currency \
                 code (like USD or CAD), so Ledgeline ignores it"
            ));
        };
        match &first {
            None => first = Some(code),
            Some(seen) if *seen != code => {
                return Some(format!(
                    "commodity {shown} has both `currency: {seen}` and `currency: {code}`; \
                     Ledgeline reads it as {seen}, the first"
                ));
            }
            Some(_) => {}
        }
    }
    let code = first?;
    // The latest earlier directive naming a code: the one this replaces.
    let replaced = earlier
        .iter()
        .rev()
        .filter(|(seen, _)| seen == commodity)
        .find_map(|(_, tags)| {
            tags.iter()
                .filter(|(key, _)| key == CURRENCY_TAG)
                .find_map(|(_, value)| parse_currency_tag(value))
        })?;
    (replaced != code).then(|| {
        format!(
            "commodity {shown} is declared again with `currency: {code}`, replacing the \
             `currency: {replaced}` an earlier directive gives it"
        )
    })
}

/// `commodity` as a message names it: the empty (bare-number) commodity has
/// no symbol to show.
fn display_symbol(commodity: &Commodity) -> &str {
    if commodity.0.is_empty() {
        "(no symbol)"
    } else {
        &commodity.0
    }
}

/// One journal's currency identity: which ISO-4217 code each of its currency
/// commodities stands for, and back.
///
/// A `currency:` tag on a `commodity` directive says it outright and wins
/// (`commodity $1,000.00 ; currency: CAD`); otherwise Ledgeline's built-in
/// table decides ([`currency_iso_code`]), so an untagged `$` is the US
/// dollar. Cheap to build: it reads only the commodity directives' tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrencyCodes {
    /// Commodity symbol → the code its first readable `currency:` tag names.
    declared: HashMap<String, String>,
}

impl CurrencyCodes {
    /// Read the `currency:` tags off a journal's commodity directives
    /// (`Journal::commodity_tags`). A symbol tagged more than once keeps the
    /// first readable value in that list, which holds its latest declaration's
    /// tags first: a later directive's tag wins, as in hledger, and of two on
    /// one directive the first. An unreadable value is ignored
    /// ([`parse_currency_tag`]).
    #[must_use]
    pub fn from_tags(commodity_tags: &[(Commodity, Vec<(String, String)>)]) -> Self {
        let mut declared: HashMap<String, String> = HashMap::new();
        for (commodity, tags) in commodity_tags {
            let code = tags
                .iter()
                .filter(|(key, _)| key == CURRENCY_TAG)
                .find_map(|(_, value)| parse_currency_tag(value));
            if let Some(code) = code {
                declared.entry(commodity.0.clone()).or_insert(code);
            }
        }
        Self { declared }
    }

    /// The ISO-4217 code `commodity` stands for in this journal: its
    /// `currency:` tag, else the built-in table. `None` when neither says
    /// (`¥` untagged, `AAPL`).
    #[must_use]
    pub fn iso_code<'a>(&'a self, commodity: &'a str) -> Option<&'a str> {
        self.declared
            .get(commodity)
            .map(String::as_str)
            .or_else(|| currency_iso_code(commodity))
    }

    /// Whether a readable `currency:` tag declares `commodity` a currency.
    #[must_use]
    pub fn is_tagged(&self, commodity: &str) -> bool {
        self.declared.contains_key(commodity)
    }

    /// Money in `iso` can be written in `commodity`: `commodity` stands for
    /// that code ([`Self::iso_code`]), or it is an untagged glyph naming
    /// several currencies, `iso` among them. An untagged `¥` (or `￥`) takes
    /// JPY and CNY, `kr` SEK, NOK, DKK and ISK, `₨` PKR, LKR, NPR and INR, so
    /// books kept in `¥` go on writing `¥` whichever one they mean. A tag
    /// decides outright: a `¥` tagged CNY takes no JPY.
    #[must_use]
    pub fn fits(&self, commodity: &str, iso: &str) -> bool {
        match self.iso_code(commodity) {
            Some(code) => code == iso,
            None => matches!(glyph(commodity), Some(Glyph::Several(codes)) if codes.contains(&iso)),
        }
    }

    /// A quote reported in `currency` (a market data source's spelling, see
    /// [`quote_currency`]) is money in `commodity`: the quote's currency,
    /// with its minor-unit scale, when it [`fits`](Self::fits) `commodity`;
    /// `None` when it does not, or when either is unknown.
    #[must_use]
    pub fn quote_in<'q>(&self, currency: &'q str, commodity: &str) -> Option<QuoteCurrency<'q>> {
        quote_currency(currency).filter(|quote| self.fits(commodity, quote.iso))
    }

    /// The journal's own commodity for each ISO code it has one for: the
    /// reverse of [`Self::fits`], for writing a value known only by its code
    /// (a fetched price, an exchange rate) in the journal's spelling.
    ///
    /// Several commodities can stand for one code (`$` and `USD`). The one
    /// written most wins, counting posting amounts and their costs (a posting
    /// an `=` rule generated is skipped), ties to the first seen; then a
    /// commodity only prices are in; then one only a `commodity` directive
    /// names. A commodity that stands for the code ([`Self::iso_code`]) comes
    /// before an untagged glyph that only might: books writing both `JPY` and
    /// `¥` get yen in `JPY`, and `¥` for the yuan. A code the journal has no
    /// commodity for is absent.
    #[must_use]
    pub fn commodities_by_iso(&self, journal: &Journal) -> BTreeMap<String, Commodity> {
        let mut counts: Vec<(&Commodity, usize)> = Vec::new();
        let mut slot: HashMap<&Commodity, usize> = HashMap::new();
        let written = written_amounts(&journal.transactions).flat_map(|(_, amount)| {
            std::iter::once(&amount.commodity)
                .chain(amount.effective_cost().map(|cost| &cost.amount.commodity))
        });
        for commodity in written {
            let index = *slot.entry(commodity).or_insert_with(|| {
                counts.push((commodity, 0));
                counts.len() - 1
            });
            counts[index].1 += 1;
        }
        // Stable: equal counts keep first-seen order.
        counts.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        let candidates = counts
            .into_iter()
            .map(|(commodity, _)| commodity)
            .chain(journal.prices.target_styles().map(|(target, _)| target))
            .chain(
                journal
                    .commodity_styles
                    .iter()
                    .map(|(commodity, _)| commodity),
            )
            .chain(
                journal
                    .commodity_tags
                    .iter()
                    .map(|(commodity, _)| commodity),
            );
        let mut by_iso: BTreeMap<String, Commodity> = BTreeMap::new();
        let mut several: Vec<(&Commodity, &[&str])> = Vec::new();
        for commodity in candidates {
            match self.iso_code(&commodity.0) {
                Some(iso) => {
                    by_iso
                        .entry(iso.to_string())
                        .or_insert_with(|| commodity.clone());
                }
                None => {
                    if let Some(Glyph::Several(codes)) = glyph(&commodity.0) {
                        several.push((commodity, codes));
                    }
                }
            }
        }
        for (commodity, codes) in several {
            for iso in codes {
                by_iso
                    .entry((*iso).to_string())
                    .or_insert_with(|| commodity.clone());
            }
        }
        by_iso
    }
}

/// A quote's currency as a market data source reports it, read as an
/// ISO-4217 code and a minor-unit scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuoteCurrency<'a> {
    /// The currency, as an ISO-4217 code (`GBP` for a quote in pence).
    pub iso: &'a str,
    /// How many decimal places the quote is shifted by: 2 for a quote in
    /// hundredths of [`Self::iso`] (pence, cents, agorot), else 0.
    pub minor_places: u32,
}

impl QuoteCurrency<'_> {
    /// `quantity`, quoted in this currency, in whole units of [`Self::iso`]:
    /// 7,100 pence is 71 pounds. Exact.
    ///
    /// # Errors
    /// [`DecError::Overflow`] when the shifted scale leaves `u32`, which no
    /// parsed quote reaches.
    pub fn to_major(&self, quantity: Dec) -> Result<Dec, DecError> {
        if self.minor_places == 0 {
            return Ok(quantity);
        }
        quantity.mul(Dec::new(1, self.minor_places))
    }
}

/// `code`, a quote currency as Yahoo Finance's chart `meta.currency` spells
/// it, as an ISO code and scale. Exchanges that quote in hundredths say so in
/// a code of their own: `GBp` (pence, London), `ZAc` (cents, Johannesburg) and
/// `ILA` (agorot, Tel Aviv); `GBX` and `ZAC` are the same units as other data
/// vendors spell them. Any other three capitals are the code itself. `None`
/// for anything that is not a currency code at all.
#[must_use]
pub fn quote_currency(code: &str) -> Option<QuoteCurrency<'_>> {
    let minor = |iso| {
        Some(QuoteCurrency {
            iso,
            minor_places: 2,
        })
    };
    match code.trim() {
        "GBp" | "GBX" => minor("GBP"),
        "ZAc" | "ZAC" => minor("ZAR"),
        "ILA" => minor("ILS"),
        code if is_code_shape(code) => Some(QuoteCurrency {
            iso: code,
            minor_places: 0,
        }),
        _ => None,
    }
}

/// An active ISO-4217 alphabetic code.
///
/// Every code is three ASCII capitals, so anything else is rejected before the
/// table: the table is a chain of string comparisons, and this runs for every
/// amount in the journal, most of them `$`.
pub(crate) fn is_iso_code(commodity: &str) -> bool {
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
            "$", "€", "£", "¥", "US$", "C$", "A$", "HK$", "NZ$", "S$", "₹", "₩", "₽", "₺", "₪",
            "฿", "₱", "₫", "₴", "₦", "R$", "zł", "kr", "₨", "￥",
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

    fn tags(symbol: &str, pairs: &[(&str, &str)]) -> (Commodity, Vec<(String, String)>) {
        (
            Commodity(symbol.to_string()),
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        )
    }

    #[test]
    fn a_readable_currency_tag_makes_any_symbol_money() {
        let tagged = Currencies::default().with_currency_tags(&[
            tags("Rs", &[("currency", "inr")]),
            tags("Bs", &[("currency", "bolivar")]),
            tags("INFY", &[("name", "Infosys")]),
        ]);
        assert!(tagged.is_currency("Rs"));
        assert!(!tagged.is_security("Rs"));
        // Unreadable, and absent: still securities.
        assert!(tagged.is_security("Bs"));
        assert!(tagged.is_security("INFY"));
        assert!(Currencies::default().is_security("Rs"));
    }

    #[test]
    fn a_currency_tag_is_three_letters_in_any_case() {
        for (value, code) in [
            ("CAD", "CAD"),
            ("  XAU ", "XAU"),
            ("cad", "CAD"),
            ("Cad", "CAD"),
        ] {
            assert_eq!(
                parse_currency_tag(value).as_deref(),
                Some(code),
                "{value:?}"
            );
        }
        for value in ["CA", "CADX", "C$", "", "C D", "ÇAD", "US1"] {
            assert_eq!(parse_currency_tag(value), None, "{value:?}");
        }
    }

    #[test]
    fn a_currency_tag_overrides_the_built_in_table() {
        let codes = CurrencyCodes::from_tags(&[
            tags("$", &[("currency", "CAD")]),
            tags("¥", &[("currency", " JPY ")]),
            tags("Rs", &[("currency", "INR")]),
            tags("kr", &[("currency", "sek")]),
            tags("€", &[("currency", "euro")]),
            tags("VTI", &[("type", "stock")]),
        ]);
        assert_eq!(codes.iso_code("$"), Some("CAD"));
        assert_eq!(codes.iso_code("¥"), Some("JPY"));
        assert_eq!(codes.iso_code("Rs"), Some("INR"));
        assert_eq!(codes.iso_code("kr"), Some("SEK"), "read in capitals");
        // An unreadable value is ignored: the table decides.
        assert_eq!(codes.iso_code("€"), Some("EUR"));
        assert_eq!(codes.iso_code("£"), Some("GBP"));
        assert_eq!(codes.iso_code("VTI"), None);
        // No tags: `$` is the US dollar.
        assert_eq!(CurrencyCodes::default().iso_code("$"), Some("USD"));
        // Only a readable tag declares a currency.
        assert!(codes.is_tagged("Rs"));
        assert!(!codes.is_tagged("€"));
        assert!(!codes.is_tagged("£"));
        assert!(!codes.is_tagged("VTI"));
    }

    #[test]
    fn the_first_readable_currency_tag_wins() {
        let codes = CurrencyCodes::from_tags(&[
            tags("$", &[("currency", "nope"), ("currency", "AUD")]),
            tags("$", &[("currency", "NZD")]),
        ]);
        assert_eq!(codes.iso_code("$"), Some("AUD"));
    }

    #[test]
    fn a_bad_or_contradicting_currency_tag_is_a_problem() {
        let dollar = Commodity("$".to_string());
        let problem = |tags: &[(&str, &str)], earlier: &[(Commodity, Vec<(String, String)>)]| {
            currency_tag_problem(&dollar, &self::tags("$", tags).1, earlier)
        };
        assert!(problem(&[("currency", "CAD")], &[]).is_none());
        assert!(
            problem(&[("currency", "")], &[]).is_none(),
            "empty says nothing"
        );
        assert!(problem(&[("type", "cash")], &[]).is_none());
        assert!(problem(&[("currency", "cad")], &[]).is_none(), "any case");
        let bad = problem(&[("currency", "C$")], &[]).expect("a problem");
        assert!(bad.contains("`currency: C$`"), "{bad}");
        let both = problem(&[("currency", "CAD"), ("currency", "USD")], &[]).expect("a problem");
        assert!(both.contains("reads it as CAD"), "{both}");
        assert!(problem(&[("currency", "CAD"), ("currency", "cad")], &[]).is_none());
        let earlier = [tags("$", &[("currency", "CAD")])];
        let again = problem(&[("currency", "USD")], &earlier).expect("a problem");
        assert!(
            again.contains("`currency: USD`, replacing the `currency: CAD`"),
            "{again}"
        );
        assert!(problem(&[("currency", "CAD")], &earlier).is_none());
        assert!(problem(&[("currency", "cad")], &earlier).is_none());
        // Against the latest earlier directive, the one it replaces.
        let twice = [
            tags("$", &[("currency", "CAD")]),
            tags("$", &[("currency", "USD")]),
        ];
        assert!(problem(&[("currency", "USD")], &twice).is_none());
        let back = problem(&[("currency", "CAD")], &twice).expect("a problem");
        assert!(back.contains("replacing the `currency: USD`"), "{back}");
    }

    #[test]
    fn quote_currencies_in_hundredths_are_read_as_their_currency() {
        let pence = quote_currency("GBp").expect("pence");
        assert_eq!((pence.iso, pence.minor_places), ("GBP", 2));
        assert_eq!(
            pence.to_major(Dec::new(710_000, 2)).expect("exact"),
            Dec::new(71, 0)
        );
        for (code, iso) in [
            ("GBX", "GBP"),
            ("ZAc", "ZAR"),
            ("ZAC", "ZAR"),
            ("ILA", "ILS"),
        ] {
            let quote = quote_currency(code).expect(code);
            assert_eq!((quote.iso, quote.minor_places), (iso, 2), "{code}");
        }
        let dollars = quote_currency("USD").expect("dollars");
        assert_eq!((dollars.iso, dollars.minor_places), ("USD", 0));
        assert_eq!(
            dollars.to_major(Dec::new(18_500, 2)).expect("as is"),
            Dec::new(18_500, 2)
        );
        for code in ["", "usd", "US", "USDT", "$"] {
            assert_eq!(quote_currency(code), None, "{code:?}");
        }
    }

    #[test]
    fn a_quote_fits_a_commodity_standing_for_its_code() {
        let cad = CurrencyCodes::from_tags(&[tags("$", &[("currency", "CAD")])]);
        assert!(cad.quote_in("CAD", "$").is_some());
        assert!(cad.quote_in("USD", "$").is_none());
        let none = CurrencyCodes::default();
        assert!(none.quote_in("USD", "$").is_some());
        assert!(none.quote_in("EUR", "€").is_some());
        assert_eq!(none.quote_in("GBp", "£").map(|q| q.minor_places), Some(2));
        assert!(none.quote_in("USD", "AAPL").is_none());
        assert!(
            none.quote_in("USD", "").is_none(),
            "bare numbers say nothing"
        );
    }

    /// An untagged glyph naming several currencies takes money in any of
    /// them, and nothing else; a tag narrows it to one.
    #[test]
    fn an_untagged_glyph_fits_each_currency_it_names() {
        let none = CurrencyCodes::default();
        for (glyph, codes) in [
            ("¥", &["JPY", "CNY"][..]),
            ("￥", &["JPY", "CNY"][..]),
            ("kr", &["SEK", "NOK", "DKK", "ISK"][..]),
            ("₨", &["PKR", "LKR", "NPR", "INR"][..]),
        ] {
            for iso in codes {
                assert!(none.fits(glyph, iso), "{glyph} {iso}");
                assert!(none.quote_in(iso, glyph).is_some(), "{glyph} {iso}");
            }
            assert!(!none.fits(glyph, "USD"), "{glyph}");
            assert_eq!(none.iso_code(glyph), None, "{glyph} has no one code");
        }
        assert!(!none.fits("kr", "EUR"));
        let yuan = CurrencyCodes::from_tags(&[tags("¥", &[("currency", "CNY")])]);
        assert!(yuan.fits("¥", "CNY"));
        assert!(!yuan.fits("¥", "JPY"), "the tag decides");
        assert!(none.fits("$", "USD"));
        assert!(!none.fits("$", "CAD"));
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

    /// A price written in an ISO code makes the code money, though no posting
    /// moves it (`P SAP 180 EUR`, `P USD INR83`). Only the commodity a price
    /// is written IN counts, and only an ISO code: `P BTC 15 ETH` prices in a
    /// coin, and `P BND $72` prices the fund, not in it.
    #[test]
    fn an_iso_code_a_price_is_written_in_is_money() {
        let priced_in = [
            Commodity("EUR".to_string()),
            Commodity("INR".to_string()),
            Commodity("ETH".to_string()),
            Commodity("$".to_string()),
        ];
        let known = Currencies::default().with_priced_codes(&priced_in);
        assert!(known.is_currency("EUR"));
        assert!(known.is_currency("INR"));
        assert!(known.is_security("ETH"));
        assert!(known.is_security("BND"));
        assert!(Currencies::default().is_security("EUR"));
    }

    /// Bare-number amounts are money wherever they sit, like a glyph: a book
    /// written in them has no holdings to price.
    #[test]
    fn the_empty_commodity_is_always_money() {
        assert!(Currencies::default().is_currency(""));
    }
}
