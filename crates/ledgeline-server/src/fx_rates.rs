//! **Exchange rates** for the currencies the user ticks (`exchangeRates`):
//! the `P` lines that connect a book's currencies, fetched from Yahoo
//! Finance's `EURUSD=X` tickers by the same Update prices button and
//! automatic updates that price stocks (`prices_api`, `auto_prices`).
//!
//! This is the pure half: which currencies a book has, what each one's rate
//! is fetched as, and when one is wanted. It reads a parsed journal and does
//! no I/O.
//!
//! # The book's currencies
//!
//! The commodities its postings use as money ([`Currencies::is_currency`]): a
//! currency glyph, or an ISO code used as money. Never a security, and never a
//! counting unit such as reward points. Most used first, by how many posting
//! amounts are in each, a tie keeping the first seen (the Holdings base's
//! rule). The first is the **base**, which a rate is priced in by default. A
//! book with one currency has nothing to connect, so it lists none.
//!
//! # The pair
//!
//! In this order, for a currency `C`:
//!
//! 1. Books that already price `C` against the base, either way round, keep
//!    the direction of their latest such `P` line: `P $ ₹83` books get
//!    `USDINR=X`, written as `P DATE $ ₹…`; `P ₹ $0.012` books get `INRUSD=X`.
//! 2. Else books that price `C` against another currency keep that pair, as
//!    written: rupee books holding euros priced `P € $1.08` go on getting
//!    `EURUSD=X`. The latest such line decides, and a pair another of the
//!    book's currencies already takes falls through to 3.
//! 3. Else `C` is priced in the base.
//!
//! Each side needs an ISO code ([`CurrencyCodes::iso_code`]: its `currency:`
//! tag, else the built-in table), so an untagged `¥` asks for a tag instead,
//! and two symbols for one currency (`$` and `USD`) need no rate.
//!
//! # When a rate is wanted: held or used
//!
//! A currency is held while an asset or liability account (by declared type)
//! has a balance in it, and used on any date a posting amount or cost is in
//! it. Its `last_held` is today while it is held, else the last date it was
//! used. The updaters ask of it exactly what they ask of a stock: a rate for
//! date D is wanted only when D is on or before its `last_held`. Tick € for a
//! trip, and rates are fetched while the trip lasts; once the € balance is
//! back to zero and the postings stop, nothing more is fetched.
//!
//! # Consent
//!
//! The list makes no request on its own. Rates ride on the prices opt-in, a
//! press of Update prices or `autoPrices`, and tell Yahoo only which
//! currencies the books hold.

use std::collections::{BTreeSet, HashMap, HashSet};

use ledgeline_core::Dec;
use ledgeline_core::holdings::{Currencies, CurrencyCodes};
use ledgeline_core::model::{Commodity, Journal};
use ledgeline_core::reports::{AccountType, AccountTypes, ReportError, account_decls};

use crate::prices_api::WirePriceSymbol;

/// What one currency's rate is fetched as and written in. The side a `P`
/// line prices is the [`WirePriceSymbol::symbol`] this rides in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RatePair {
    /// The book's currency this rate is for: one side of the pair.
    pub(crate) currency: Commodity,
    /// The commodity the rate is written in: `$` in `P DATE € $1.08`.
    pub(crate) to: Commodity,
    /// The priced side's ISO code (`EUR`), which also names a new prices
    /// file for it (`prices/EUR.prices`).
    pub(crate) from_iso: String,
    /// [`Self::to`]'s ISO code: the currency Yahoo's reply must be in.
    pub(crate) to_iso: String,
}

impl RatePair {
    /// Yahoo Finance's ticker for one `from` in `to`: `EURUSD=X`.
    pub(crate) fn ticker(&self) -> String {
        format!("{}{}=X", self.from_iso, self.to_iso)
    }
}

/// One of the book's currencies other than the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RateCandidate {
    /// The currency, as the books write it.
    pub(crate) commodity: Commodity,
    /// Its ISO code, when Ledgeline knows it.
    pub(crate) iso: Option<String>,
    /// The last date on or before today it was held or used: today while an
    /// asset or liability account holds it. `None`: never held or used.
    pub(crate) last_held: Option<String>,
    /// What its rate is fetched as, or why it can't be.
    pub(crate) symbol: Result<WirePriceSymbol, String>,
    /// Every date a `P` line prices its pair, either way round.
    pub(crate) priced_on: BTreeSet<String>,
}

/// A book's currencies as the rate updater sees them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BookRates {
    /// The most-used currency. `None` for a book with fewer than two.
    pub(crate) base: Option<Commodity>,
    /// Every other currency, most used first. Bare numbers are never one:
    /// they have no symbol to tick.
    pub(crate) candidates: Vec<RateCandidate>,
}

/// A rate that can be fetched: its candidate, the symbol it rides in, and its
/// last held-or-used date.
pub(crate) type Fetchable<'a> = (&'a RateCandidate, &'a WirePriceSymbol, &'a str);

impl BookRates {
    /// The candidates `ticked` names whose rate can be fetched and which were
    /// held or used at some point, most used first.
    pub(crate) fn fetchable<'a>(
        &'a self,
        ticked: &'a [String],
    ) -> impl Iterator<Item = Fetchable<'a>> + 'a {
        self.candidates
            .iter()
            .filter(move |candidate| ticked.contains(&candidate.commodity.0))
            .filter_map(|candidate| {
                Some((
                    candidate,
                    candidate.symbol.as_ref().ok()?,
                    candidate.last_held.as_deref()?,
                ))
            })
    }
}

/// How one currency is used, from one pass over the postings.
struct Usage<'j> {
    /// Posting amounts in it, `=`-rule postings left out (the count the
    /// Holdings base is chosen by).
    count: usize,
    /// Its balance in each asset and liability account, on or before today.
    /// Per account: cash in one and a card owed in another both hold it, even
    /// when they add up to nothing.
    held: HashMap<&'j str, Dec>,
    /// The last date on or before today a posting amount or cost is in it.
    last_used: Option<&'j str>,
}

/// The latest `P` line seen between a candidate and one counterpart.
#[derive(Clone, Copy)]
struct Latest<'j> {
    date: &'j str,
    from: &'j Commodity,
    to: &'j Commodity,
}

/// `journal`'s currencies and the rate each one is fetched as, held or used
/// as of `today`. See the module docs.
///
/// # Errors
/// [`ReportError::Decimal`] when a balance overflows.
pub(crate) fn book_rates(journal: &Journal, today: &str) -> Result<BookRates, ReportError> {
    let types = AccountTypes::new(&account_decls(journal));
    let currencies =
        Currencies::from_journal(&journal.transactions, |account| types.resolve(account))
            .with_currency_tags(&journal.commodity_tags);
    let codes = CurrencyCodes::from_tags(&journal.commodity_tags);
    let is_money = |commodity: &str| {
        currencies.is_currency(commodity) && !currencies.is_counting_unit(commodity)
    };

    let mut order: Vec<&str> = Vec::new();
    let mut usage: HashMap<&str, Usage> = HashMap::new();
    for txn in &journal.transactions {
        for posting in &txn.postings {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            let dated = date <= today;
            let account = posting.account.0.as_str();
            let holds = dated
                && (types.is_type(account, AccountType::Asset)
                    || types.is_type(account, AccountType::Liability));
            for amount in &posting.amounts {
                let costed = amount.effective_cost().map(|cost| &cost.amount.commodity.0);
                for (commodity, is_amount) in std::iter::once((&amount.commodity.0, true))
                    .chain(costed.map(|commodity| (commodity, false)))
                {
                    if !is_money(commodity) {
                        continue;
                    }
                    let entry = usage.entry(commodity.as_str()).or_insert_with(|| {
                        order.push(commodity.as_str());
                        Usage {
                            count: 0,
                            held: HashMap::new(),
                            last_used: None,
                        }
                    });
                    if is_amount && posting.generated.is_none() {
                        entry.count += 1;
                    }
                    if dated && entry.last_used.is_none_or(|last| last < date) {
                        entry.last_used = Some(date);
                    }
                    if is_amount && holds {
                        let balance = entry.held.entry(account).or_insert_with(Dec::zero);
                        *balance = balance.add(amount.quantity)?;
                    }
                }
            }
        }
    }
    // Stable: a tie keeps the first seen.
    order.sort_by_key(|commodity| std::cmp::Reverse(usage[commodity].count));
    let Some((&base, rest)) = order.split_first().filter(|(_, rest)| !rest.is_empty()) else {
        return Ok(BookRates::default());
    };
    let wanted: HashSet<&str> = rest
        .iter()
        .copied()
        .filter(|commodity| !commodity.is_empty())
        .collect();

    // One pass over the prices. Which candidates a row speaks for is worked
    // out once per run of rows of one pair.
    let mut with_base: HashMap<&str, Latest> = HashMap::new();
    let mut with_other: HashMap<&str, Latest> = HashMap::new();
    let mut dates: HashMap<(&str, &str), BTreeSet<String>> = HashMap::new();
    let mut pair: Option<(&Commodity, &Commodity)> = None;
    let mut speaks_for: Vec<(&str, &str)> = Vec::new();
    for price in &journal.prices {
        let (from, to) = (price.commodity(), price.target());
        if !pair.is_some_and(|(seen_from, seen_to)| {
            std::ptr::eq(seen_from, from) && std::ptr::eq(seen_to, to)
        }) {
            pair = Some((from, to));
            speaks_for.clear();
            for (side, other) in [(from, to), (to, from)] {
                let connects = wanted.contains(side.0.as_str())
                    && side != other
                    && codes
                        .iso_code(&other.0)
                        .is_some_and(|code| codes.iso_code(&side.0) != Some(code));
                if connects {
                    speaks_for.push((side.0.as_str(), other.0.as_str()));
                }
            }
        }
        for &(candidate, other) in &speaks_for {
            dates
                .entry((candidate, other))
                .or_default()
                .insert(price.date().to_string());
            let latest = if other == base {
                &mut with_base
            } else {
                &mut with_other
            };
            let seen = Latest {
                date: price.date(),
                from,
                to,
            };
            latest
                .entry(candidate)
                .and_modify(|held| {
                    if seen.date > held.date {
                        *held = seen;
                    }
                })
                .or_insert(seen);
        }
    }

    let mut claimed: HashSet<String> = HashSet::new();
    let candidates = rest
        .iter()
        .filter(|commodity| !commodity.is_empty())
        .map(|&name| {
            let commodity = Commodity(name.to_string());
            let found = &usage[name];
            let last_held = if found.held.values().all(Dec::is_zero) {
                found.last_used.map(str::to_string)
            } else {
                Some(today.to_string())
            };
            let other_pair = with_other.get(name).filter(|latest| {
                ticker_of(&codes, latest.from, latest.to)
                    .is_none_or(|ticker| !claimed.contains(&ticker))
            });
            let (from, to): (&str, &str) = with_base
                .get(name)
                .or(other_pair)
                .map_or((name, base), |latest| (&latest.from.0, &latest.to.0));
            let counterpart = if from == name { to } else { from };
            let from = Commodity(from.to_string());
            let symbol =
                rate_pair(&codes, &commodity, &from, &Commodity(to.to_string())).map(|pair| {
                    claimed.insert(pair.ticker());
                    WirePriceSymbol::rate(&from, pair)
                });
            let priced_on = dates.remove(&(name, counterpart)).unwrap_or_default();
            RateCandidate {
                iso: codes.iso_code(name).map(str::to_string),
                commodity,
                last_held,
                symbol,
                priced_on,
            }
        })
        .collect();
    Ok(BookRates {
        base: Some(Commodity(base.to_string())),
        candidates,
    })
}

/// `from` in `to`'s Yahoo ticker, when both have a code.
fn ticker_of(codes: &CurrencyCodes, from: &Commodity, to: &Commodity) -> Option<String> {
    Some(format!(
        "{}{}=X",
        codes.iso_code(&from.0)?,
        codes.iso_code(&to.0)?
    ))
}

/// `currency`'s rate as `P DATE from to…`, or why it can't be fetched.
fn rate_pair(
    codes: &CurrencyCodes,
    currency: &Commodity,
    from: &Commodity,
    to: &Commodity,
) -> Result<RatePair, String> {
    let code = |commodity: &Commodity| {
        codes
            .iso_code(&commodity.0)
            .map(str::to_string)
            .ok_or_else(|| no_code(commodity))
    };
    let (from_iso, to_iso) = (code(from)?, code(to)?);
    if from_iso == to_iso {
        let other = if from == currency { to } else { from };
        return Err(format!(
            "{} and {} are both {from_iso}, so there is no rate between them.",
            shown(currency),
            shown(other)
        ));
    }
    Ok(RatePair {
        currency: currency.clone(),
        to: to.clone(),
        from_iso,
        to_iso,
    })
}

/// Why `commodity` has no rate to look up: it has no currency code.
fn no_code(commodity: &Commodity) -> String {
    if commodity.0.is_empty() {
        return "Amounts with no commodity symbol have no currency code, so no rate can be \
                looked up against them. Say which currency they are with a commodity \
                directive, such as commodity 1,000.00 ; currency: USD."
            .to_string();
    }
    format!(
        "{} has no currency code Ledgeline knows, so no rate can be looked up for it. Add a \
         currency: tag with its code to its commodity directive, such as \
         commodity {} 1,000 ; currency: JPY.",
        commodity.0, commodity.0
    )
}

/// `commodity` as a message names it.
fn shown(commodity: &Commodity) -> &str {
    if commodity.0.is_empty() {
        "(no symbol)"
    } else {
        &commodity.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::parse_journal;

    fn rates(text: &str, today: &str) -> BookRates {
        let journal = parse_journal(text, "t.journal").expect("parses");
        book_rates(&journal, today).expect("no overflow")
    }

    fn names(rates: &BookRates) -> Vec<&str> {
        rates
            .candidates
            .iter()
            .map(|candidate| candidate.commodity.0.as_str())
            .collect()
    }

    fn candidate<'a>(rates: &'a BookRates, name: &str) -> &'a RateCandidate {
        rates
            .candidates
            .iter()
            .find(|candidate| candidate.commodity.0 == name)
            .unwrap_or_else(|| panic!("no {name} in {:?}", names(rates)))
    }

    /// `(P line's commodity, written in, ticker)` for `name`.
    fn fetched_as(rates: &BookRates, name: &str) -> (String, String, String) {
        let symbol = candidate(rates, name)
            .symbol
            .as_ref()
            .unwrap_or_else(|note| panic!("{name}: {note}"));
        let pair = symbol.rate.as_ref().expect("a rate");
        (
            symbol.symbol.clone(),
            pair.to.0.clone(),
            symbol.yahoo_ticker.clone(),
        )
    }

    fn triple(from: &str, to: &str, ticker: &str) -> (String, String, String) {
        (from.to_string(), to.to_string(), ticker.to_string())
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/conversions")
                .join(name),
        )
        .expect("the fixture reads")
    }

    /// The invented rupee books: ₹ is the most used, then `$` and `€`.
    /// Reward points, AI tokens and the stocks are not currencies.
    #[test]
    fn the_books_currencies_are_listed_most_used_first_without_the_base() {
        let rates = rates(&fixture("multi-currency.journal"), "2026-07-01");
        assert_eq!(rates.base, Some(Commodity("₹".to_string())));
        assert_eq!(names(&rates), ["$", "€"]);
        assert_eq!(candidate(&rates, "€").iso.as_deref(), Some("EUR"));
    }

    /// `$` is already priced in rupees, so it keeps `P $ ₹`; `€` is priced
    /// in dollars, so it keeps `P € $` rather than starting a rupee series.
    /// The priced dates are the pair's, either way round.
    #[test]
    fn a_currency_keeps_the_pair_its_books_already_price() {
        let rates = rates(&fixture("multi-currency.journal"), "2026-07-01");
        assert_eq!(fetched_as(&rates, "$"), triple("$", "₹", "USDINR=X"));
        assert_eq!(fetched_as(&rates, "€"), triple("€", "$", "EURUSD=X"));
        let dates = |name| {
            candidate(&rates, name)
                .priced_on
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(dates("$"), ["2026-01-01", "2026-04-01", "2026-06-30"]);
        assert_eq!(dates("€"), ["2026-01-01", "2026-06-30"]);
    }

    const DOLLAR_BOOKS: &str = "\
account assets:bank      ; type: C
account assets:cash:eur  ; type: C
account liabilities:card ; type: L
account expenses:travel  ; type: X
account equity:opening   ; type: E

2026-01-01 opening
    assets:bank        $5,000.00
    equity:opening

2026-01-02 coffee
    expenses:travel       $4.00
    assets:bank

2026-01-03 coffee
    expenses:travel       $4.00
    assets:bank
";

    /// With no rate on record the currency is priced in the base, and a pair
    /// written the other way round keeps its direction.
    #[test]
    fn a_new_currency_is_priced_in_the_base_and_a_reversed_pair_stays_reversed() {
        let trip = "\
2026-03-05 dinner in Paris
    expenses:travel      €80.00 @@ $88.00
    liabilities:card
";
        let rates = rates(&format!("{DOLLAR_BOOKS}\n{trip}"), "2026-07-01");
        assert_eq!(fetched_as(&rates, "€"), triple("€", "$", "EURUSD=X"));

        let reversed = format!("{DOLLAR_BOOKS}\nP 2026-02-01 $ €0.92\n\n{trip}");
        let rates = super::tests::rates(&reversed, "2026-07-01");
        assert_eq!(fetched_as(&rates, "€"), triple("$", "€", "USDEUR=X"));
        assert_eq!(
            candidate(&rates, "€").priced_on.iter().collect::<Vec<_>>(),
            ["2026-02-01"]
        );
    }

    /// A `currency:` tag makes a symbol money even when nothing about its
    /// spelling says so, so `Rs` is offered a rate like any glyph would be.
    #[test]
    fn a_currency_tag_makes_a_plain_symbol_a_rate_candidate() {
        let rupees = "\
commodity Rs1,000.00 ; currency: INR

2026-03-05 dinner in Mumbai
    expenses:travel      Rs800.00 @@ $9.60
    liabilities:card
";
        let rates = rates(&format!("{DOLLAR_BOOKS}\n{rupees}"), "2026-07-01");
        assert_eq!(fetched_as(&rates, "Rs"), triple("Rs", "$", "INRUSD=X"));
    }

    /// €100 in the bank and €100 owed on a card add up to nothing, but both are
    /// still euros to value.
    #[test]
    fn a_currency_held_in_one_account_and_owed_in_another_is_held() {
        let books = "account assets:bank  ; type: C\naccount liabilities:card  ; type: L\n\n\
            2026-01-05 open\n    assets:bank  $900.00\n    equity:opening\n\n\
            2026-01-06 open\n    assets:bank  €100.00\n    equity:opening\n\n\
            2026-01-07 trip\n    expenses:travel  €100.00\n    liabilities:card\n\n\
            2026-01-08 rent\n    expenses:rent  $500.00\n    assets:bank\n";
        assert_eq!(
            candidate(&rates(books, "2026-06-30"), "€")
                .last_held
                .as_deref(),
            Some("2026-06-30")
        );
    }

    /// Held: today while an asset or liability account has a balance in it.
    /// Used: the last posting amount or cost in it. A card-paid dinner is
    /// used on its date only; cash held is held today; cash spent to zero
    /// stops on the day it was spent.
    #[test]
    fn last_held_is_today_while_held_else_the_last_use() {
        let dinner = "\
2026-03-05 dinner in Paris
    expenses:travel      €80.00 @@ $88.00
    liabilities:card
";
        let rates_now = rates(&format!("{DOLLAR_BOOKS}\n{dinner}"), "2026-07-01");
        assert_eq!(
            candidate(&rates_now, "€").last_held.as_deref(),
            Some("2026-03-05")
        );

        let cash = "\
2026-03-01 euros for the trip
    assets:cash:eur      €200.00 @@ $216.00
    assets:bank

2026-03-04 lunch
    expenses:travel       €50.00
    assets:cash:eur
";
        let books = format!("{DOLLAR_BOOKS}\n{cash}");
        assert_eq!(
            candidate(&rates(&books, "2026-07-01"), "€")
                .last_held
                .as_deref(),
            Some("2026-07-01"),
            "€150 still held"
        );
        let spent = format!(
            "{books}\n2026-03-08 the rest\n    expenses:travel   €150.00\n    assets:cash:eur\n"
        );
        assert_eq!(
            candidate(&rates(&spent, "2026-07-01"), "€")
                .last_held
                .as_deref(),
            Some("2026-03-08"),
            "spent to zero on the 8th"
        );
        assert_eq!(
            candidate(&rates(&spent, "2026-03-02"), "€")
                .last_held
                .as_deref(),
            Some("2026-03-02"),
            "later postings don't count yet"
        );
    }

    /// One currency, or one plus bare numbers, has nothing to connect.
    #[test]
    fn a_single_currency_book_lists_nothing() {
        assert_eq!(rates(DOLLAR_BOOKS, "2026-07-01"), BookRates::default());
        let bare = format!("{DOLLAR_BOOKS}\n2026-01-04 x\n    (budget)  100\n");
        assert!(rates(&bare, "2026-07-01").candidates.is_empty());
    }

    /// An untagged `¥` names two currencies, so it asks for a tag; `USD`
    /// beside `$` is the same currency; a `currency:` tag decides.
    #[test]
    fn a_currency_without_a_code_or_beside_its_twin_has_no_rate() {
        let books = format!(
            "{DOLLAR_BOOKS}\n2026-03-05 sushi\n    expenses:travel   ¥3,000 @@ $20.00\n    \
             liabilities:card\n\n2026-03-06 wire\n    assets:bank   10.00 USD @@ $10.00\n    \
             liabilities:card\n"
        );
        let rates = rates(&books, "2026-07-01");
        let note = candidate(&rates, "¥").symbol.as_ref().expect_err("no code");
        assert!(note.contains("currency: tag"), "{note}");
        let note = candidate(&rates, "USD")
            .symbol
            .as_ref()
            .expect_err("the same");
        assert!(note.contains("both USD"), "{note}");

        let tagged = format!("commodity ¥1,000 ; currency: JPY\n{books}");
        assert_eq!(
            fetched_as(&super::tests::rates(&tagged, "2026-07-01"), "¥"),
            triple("¥", "$", "JPYUSD=X")
        );
    }

    /// `€` and `EUR` that the books don't alias are two commodities, each
    /// valued only by its own `P` lines (hledger 2.0.99's `bal -X $` leaves
    /// `EUR 300.00` unvalued beside `P € $1.10`), so each gets its own rate
    /// from the one ticker. Aliased (`commodity EUR ; alias: €`), they read
    /// as one commodity and are one candidate.
    #[test]
    fn two_spellings_of_one_currency_each_get_their_own_rate() {
        let spent = "\n2026-03-05 dinner\n    expenses:travel   €80.00 @@ $88.00\n    \
                     liabilities:card\n\n2026-03-06 hotel\n    expenses:travel   EUR 120.00 @@ \
                     $132.00\n    liabilities:card\n";
        let rates = rates(&format!("{DOLLAR_BOOKS}{spent}"), "2026-07-01");
        assert_eq!(fetched_as(&rates, "€"), triple("€", "$", "EURUSD=X"));
        assert_eq!(fetched_as(&rates, "EUR"), triple("EUR", "$", "EURUSD=X"));

        let aliased = format!("commodity EUR 1,000.00 ; alias: €\n{DOLLAR_BOOKS}{spent}");
        let rates = super::tests::rates(&aliased, "2026-07-01");
        assert_eq!(names(&rates), ["EUR"]);
        assert_eq!(fetched_as(&rates, "EUR"), triple("EUR", "$", "EURUSD=X"));
    }

    /// Books whose `$` is the Canadian dollar price their euros in it as
    /// such: `EURCAD=X`, written in `$`.
    #[test]
    fn a_tagged_base_names_its_own_currency_in_the_ticker() {
        let books = format!(
            "commodity $1,000.00 ; currency: CAD\n{DOLLAR_BOOKS}\n2026-03-05 dinner\n    \
             expenses:travel   €80.00 @@ $120.00\n    liabilities:card\n"
        );
        assert_eq!(
            fetched_as(&rates(&books, "2026-07-01"), "€"),
            triple("€", "$", "EURCAD=X")
        );
    }

    /// Two currencies priced against each other and not the base: the more
    /// used keeps the pair, and the other is priced in the base rather than
    /// fetching the same ticker twice.
    #[test]
    fn a_pair_is_fetched_once() {
        let books = format!(
            "{DOLLAR_BOOKS}\nP 2026-02-01 € £0.85\n\n2026-03-05 dinner\n    expenses:travel   \
             €80.00 @@ $88.00\n    liabilities:card\n\n2026-03-06 dinner\n    \
             expenses:travel   €20.00 @@ $22.00\n    liabilities:card\n\n2026-03-07 tea\n    \
             expenses:travel   £5.00 @@ $6.50\n    liabilities:card\n"
        );
        let rates = rates(&books, "2026-07-01");
        assert_eq!(names(&rates), ["€", "£"]);
        assert_eq!(fetched_as(&rates, "€"), triple("€", "£", "EURGBP=X"));
        assert_eq!(fetched_as(&rates, "£"), triple("£", "$", "GBPUSD=X"));
    }

    /// Only ticked, fetchable, ever-used currencies are fetched.
    #[test]
    fn fetchable_is_the_ticked_ones_with_a_rate_and_a_use() {
        let rates = rates(&fixture("multi-currency.journal"), "2026-07-01");
        let ticked = vec!["€".to_string(), "POINTS".to_string()];
        let found: Vec<(&str, &str)> = rates
            .fetchable(&ticked)
            .map(|(candidate, _, last)| (candidate.commodity.0.as_str(), last))
            .collect();
        assert_eq!(found, [("€", "2026-07-01")]);
        assert_eq!(rates.fetchable(&[]).count(), 0);
    }
}
