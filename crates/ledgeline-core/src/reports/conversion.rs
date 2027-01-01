//! Which commodities a report shows, and what it shows them in — hledger's
//! `cur:` query, `-B`, `-V`, `-X` and `--value=then`, for the grouped balance
//! sheet, the grouped income statement and its flows, and Accounts.
//!
//! A [`Conversion`] is applied to each posting in three steps, in hledger's
//! order:
//!
//! 1. **Filter** ([`CommodityFilter`]) on each amount's OWN commodity, before
//!    anything else — `cur:TOK -B` keeps the tokens and then shows them at what
//!    they cost.
//! 2. **At cost** (`at_cost`): an amount with a cost becomes that cost (its lot
//!    basis when it has one), as [`crate::model::Amount::at_cost_basis`] says.
//! 3. **Show in** ([`ShowIn`]): as recorded, at [market value](#market-value)
//!    (`-V`, each commodity in its own latest price's commodity), or in one
//!    commodity (`-X`).
//!
//! Balances are valued at their date (a balance sheet column's end); flows —
//! an income statement line, an Accounts change — value each posting at its
//! own date, hledger's `--value=then`. An amount no price reaches stays on the
//! row as itself and is named in [`ReportMeta::unpriced`].
//!
//! # Prices
//!
//! [`ReportPrices`] is the one price source: the journal's `P` directives, the
//! prices its costs imply (hledger's `--infer-market-prices`, explicit `P`
//! winning a same-date tie), and, lowest of all, each unit alias's fixed rate
//! (`alias: 1e-3 kTOK`). A figure valued through a cost-implied price names it
//! in [`ReportMeta::from_costs`]: such a price is only as current as the
//! purchase it came from.
//!
//! # Market value
//!
//! Market value ([`ShowIn::Market`]) reads every report the same way, through
//! one rule ([`market_rate`]). Money (a currency by [`Currencies`], or one a
//! `currency:` tag declares) is valued by its own `P` prices into other money,
//! as hledger's `-V` values it, and before any `P` directive is in effect by
//! the price its own cost implies, as `--infer-market-prices` adds. Money is
//! never valued in something that is not money, so a cost written on the
//! other leg (`$-1,000.00 @ 0.005 GLD`) leaves the dollars as dollars, where
//! hledger's `-V` would show them in GLD. Anything else is valued in money
//! and never in a share, taking, in turn:
//!
//! 1. the commodity of its own latest `P` price on or before the date
//!    (hledger's rule);
//! 2. else of the latest price its own cost implies (`10 VTI @ $250.00`);
//! 3. else of a cost written on the other leg, read backwards: when that is
//!    money (the gift above values the GLD at $200), or else when it is a
//!    share whose own value is money.
//!
//! A price in something that is not money (1, 2 or 3) leads on to the money
//! that commodity is worth, and the holding is valued in that money by
//! `-X`'s route. A swap's `-10 AAPL @@ 5 GOOG` prices AAPL in GOOG: when GOOG
//! is worth dollars the AAPL is valued in them, through its own purchase
//! price when it has one; when GOOG reaches no money, AAPL's own latest price
//! in money stands instead. The GOOG, whose one cost is 10 AAPL, is valued
//! back through the AAPL it cost, as `-X $` reads it. A commodity whose price
//! led to another is not followed again, so shares priced in each other end.
//! A book whose prices never touch money has none to value in, and reads
//! each commodity's own latest price whatever it is in, as `-V` does (and as
//! Show in offers whatever such a book's prices reach).
//!
//! Each conversion's rate is the newest price for its pair, from a `P`
//! directive or a cost, as `-V --infer-market-prices` reads it. Step 2 is
//! where Ledgeline and hledger part: `-V --infer-market-prices` reads costs
//! only before the journal's first `P` directive, so a share known only from
//! what it cost stays a share count beside priced ones, where Ledgeline
//! values it at its purchase price and names that price in
//! [`ReportMeta::from_costs`]. On books with no costs, and wherever every
//! commodity has a `P` price in money, the two agree.
//!
//! What no step reaches stays as itself on the balance sheet, the income
//! statement and Accounts, named in [`ReportMeta::unpriced`].
//!
//! # Net worth
//!
//! Net worth always values ([`Converter::worth`]). Under market value it
//! reads each commodity as above and leaves out, and names, whatever is not
//! money and has no price or cost to value it with. At cost (`-B`) keeps
//! money as it is and values anything else the same way. With a target
//! (`-X`), whatever does not reach it is left out. A book with no prices at
//! all has nothing to value against and reads as recorded.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::mixed_amount::MixedAmount;
use super::prices::{
    PriceDb, PriceLayer, UsedPrice, infer_cost_prices, mul_raw, priced_count, reverse_rate,
};
use super::types::{FromCost, ReportMeta};
use super::{AccountType, ReportError, account_decls, declared_types, is_account_type};
use crate::decimal::{Dec, DecError};
use crate::holdings::{Currencies, CurrencyCodes};
use crate::model::{Commodity, CommodityAlias, Journal, Posting, PriceDirective, Transaction};
use crate::price_table::{PriceSet, PriceTable};

/// Which commodities a report keeps, decided on each amount's own commodity
/// before any conversion: hledger's `cur:` and `not:cur:`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CommodityFilter {
    /// Every commodity.
    #[default]
    All,
    /// Only these.
    Only(BTreeSet<Commodity>),
    /// Every commodity but these.
    Except(BTreeSet<Commodity>),
}

impl CommodityFilter {
    /// Whether an amount in `commodity` stays in the report.
    #[must_use]
    pub fn keeps(&self, commodity: &Commodity) -> bool {
        match self {
            Self::All => true,
            Self::Only(kept) => kept.contains(commodity),
            Self::Except(dropped) => !dropped.contains(commodity),
        }
    }

    /// Whether the filter keeps everything.
    #[must_use]
    pub fn is_all(&self) -> bool {
        match self {
            Self::All => true,
            Self::Only(_) => false,
            Self::Except(dropped) => dropped.is_empty(),
        }
    }
}

/// What a report shows its (filtered, possibly at-cost) amounts in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ShowIn {
    /// As recorded: no valuation.
    #[default]
    AsRecorded,
    /// Market value: each commodity in the commodity of its own latest
    /// price, as the module doc says (hledger's `-V`, with a purchase price
    /// standing in for a missing `P` price). What no price reaches stays as
    /// itself.
    Market,
    /// Everything in this commodity, hledger's `-X`.
    In(Commodity),
}

/// How a report converts its amounts. The default is as recorded, every
/// commodity, no cost: the report exactly as the journal writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conversion {
    /// Which amounts stay, before anything else.
    pub filter: CommodityFilter,
    /// Amounts with a cost become that cost (hledger's `-B`), before `show_in`.
    pub at_cost: bool,
    /// What the kept amounts are shown in.
    pub show_in: ShowIn,
}

impl Conversion {
    /// Whether this is the journal as written: every commodity, no cost, no
    /// valuation.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.filter.is_all() && !self.at_cost && self.show_in == ShowIn::AsRecorded
    }

    /// The one commodity everything is shown in, when there is one.
    #[must_use]
    pub fn target(&self) -> Option<&Commodity> {
        match &self.show_in {
            ShowIn::In(target) => Some(target),
            ShowIn::AsRecorded | ShowIn::Market => None,
        }
    }
}

/// The cost-implied prices' layer of [`ReportPrices`]' database, above the
/// unit alias rates (layer 0).
const INFERRED_LAYER: usize = 1;
/// The first layer of the journal's own `P` directives.
const DECLARED_LAYER: usize = 2;

/// The prices a converted report reads: unit alias rates, then the prices the
/// journal's costs imply, then its `P` directives, each layer winning a
/// same-date tie against the ones below it (see the module doc).
#[derive(Debug, Clone)]
pub struct ReportPrices {
    db: PriceDb,
    /// Every commodity something is priced in by a market price (a `P`
    /// directive or a cost).
    targets: BTreeSet<Commodity>,
    /// Each unit alias symbol, with the commodity it is a unit of.
    aliases: BTreeMap<Commodity, Commodity>,
    /// Which commodities the journal uses as money.
    money: Money,
    /// Every commodity a `P` directive prices something in. A currency code
    /// here is money even when no posting moves it: `P USD INR83` is a rate.
    declared_targets: BTreeSet<Commodity>,
    /// Whether some price prices money or prices something in money. When
    /// none does, market value has no money to value in ([`market_rate`]).
    reaches_money: bool,
}

/// Which commodities a journal uses as money: a currency by [`Currencies`]
/// (glyphs, bare numbers, ISO codes the journal uses as money) or one a
/// `currency:` tag declares. Market value never values money into anything
/// else, and Show in offers only money when there is money to offer.
#[derive(Debug, Clone, Default)]
pub struct Money {
    currencies: Currencies,
    codes: CurrencyCodes,
}

impl Money {
    /// The money `journal` uses, by its declared account types and its
    /// `currency:` tags.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let declared = declared_types(&account_decls(journal));
        Self {
            currencies: Currencies::from_declared(&journal.transactions, &declared),
            codes: CurrencyCodes::from_tags(&journal.commodity_tags),
        }
    }

    /// [`Money::of`], and every currency code a `P` directive of `journal`
    /// prices something in, which is money even when no posting moves it
    /// (`P USD INR83` is a rate): the whole test a report's Show in makes
    /// ([`ReportPrices::is_currency`]), for a reader with the journal but no
    /// report prices. A pass over every posting, so a server builds it once
    /// per journal.
    #[must_use]
    pub fn with_rates(journal: &Journal) -> Self {
        Self::of(journal)
            .with_priced_codes(journal.prices.target_styles().map(|(target, _)| target))
    }

    /// This money, and every currency code among `priced_in`, the
    /// commodities some prices are written in
    /// ([`Currencies::with_priced_codes`], the rule's one home).
    #[must_use]
    fn with_priced_codes<'c>(self, priced_in: impl IntoIterator<Item = &'c Commodity>) -> Self {
        Self {
            currencies: self.currencies.with_priced_codes(priced_in),
            ..self
        }
    }

    /// The money `txns` use, with account types told from names alone.
    fn from_names(txns: &[Transaction]) -> Self {
        Self {
            currencies: Currencies::from_declared(txns, &BTreeMap::new()),
            codes: CurrencyCodes::default(),
        }
    }

    /// Whether `commodity` is money.
    #[must_use]
    pub fn is_money(&self, commodity: &Commodity) -> bool {
        self.currencies.is_currency(&commodity.0) || self.codes.is_tagged(&commodity.0)
    }

    /// Which of `commodities` are money in `journal` ([`Money::with_rates`]),
    /// so a chart can lead with the money its accounts hold. Ascending.
    #[must_use]
    pub fn among<'a>(
        journal: &Journal,
        commodities: impl IntoIterator<Item = &'a Commodity>,
    ) -> Vec<Commodity> {
        let money = Self::with_rates(journal);
        commodities
            .into_iter()
            .filter(|commodity| money.is_money(commodity))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// The money most accounts hold: `held` names each account with a commodity
/// it holds a nonzero amount of, and an account counts once per commodity
/// however often it is named. Ties go to the one with the most `uses`, then
/// the lexically first. `None` when no account holds money. What Home's
/// insights panel and the Insights dashboard lead with, over their income and
/// expense accounts, so a vest paid in shares or AI tokens bought in rupees
/// never lead.
pub(crate) fn most_held_money<'a>(
    held: impl IntoIterator<Item = (&'a str, &'a Commodity)>,
    is_money: impl Fn(&Commodity) -> bool,
    uses: impl Fn(&Commodity) -> usize,
) -> Option<&'a Commodity> {
    held.into_iter()
        .filter(|(_, commodity)| is_money(commodity))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .fold(
            BTreeMap::<&Commodity, usize>::new(),
            |mut accounts, (_, commodity)| {
                *accounts.entry(commodity).or_default() += 1;
                accounts
            },
        )
        .into_iter()
        .max_by_key(|&(commodity, accounts)| {
            (accounts, uses(commodity), std::cmp::Reverse(commodity))
        })
        .map(|(commodity, _)| commodity)
}

/// The money these books mostly use, which a report opens in when nobody has
/// chosen: what most income and expense accounts hold over the whole journal
/// ([`most_held_money`], the rule Home and Insights lead by). Books that earn
/// and spend no money use what most of their other accounts hold, else what
/// most of their holdings are priced in.
///
/// `None` when there is nothing to convert: the books use no money (miles,
/// hours), or every amount in them is already in it.
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub fn main_money(journal: &Journal, prices: &ReportPrices) -> Result<Option<Commodity>, DecError> {
    let mut sums: HashMap<(&str, &Commodity), Dec> = HashMap::new();
    let mut uses: BTreeMap<&Commodity, usize> = BTreeMap::new();
    for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
        for amount in &posting.amounts {
            let sum = sums
                .entry((posting.account.0.as_str(), &amount.commodity))
                .or_insert_with(Dec::zero);
            *sum = sum.add(amount.quantity)?;
            *uses.entry(&amount.commodity).or_default() += 1;
        }
    }
    let declared = declared_types(&account_decls(journal));
    let mut earns_or_spends: HashMap<&str, bool> = HashMap::new();
    let (flows, others): (Vec<_>, Vec<_>) = sums
        .iter()
        .filter(|(_, sum)| !sum.is_zero())
        .map(|(&held, _)| held)
        .partition(|&(account, _)| {
            *earns_or_spends.entry(account).or_insert_with(|| {
                is_account_type(account, &declared, AccountType::Revenue)
                    || is_account_type(account, &declared, AccountType::Expense)
            })
        });
    let most = |held: Vec<(&str, &Commodity)>| {
        most_held_money(
            held,
            |commodity| prices.is_currency(commodity),
            |commodity| uses.get(commodity).copied().unwrap_or(0),
        )
        .cloned()
    };
    let main = most(flows).or_else(|| most(others)).or_else(|| {
        let priced_in = prices.db.base_candidates();
        priced_in.iter().find(|c| prices.is_currency(c)).cloned()
    });
    Ok(main.filter(|main| uses.keys().any(|commodity| *commodity != main)))
}

impl ReportPrices {
    /// The prices `journal` reads: its `P` directives, the prices its costs
    /// imply and its unit aliases' rates, with its declared account types and
    /// `currency:` tags saying which commodities are money.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while inferring a price.
    pub fn of(journal: &Journal) -> Result<Self, DecError> {
        Ok(Self::new(
            &journal.transactions,
            &journal.prices,
            &journal.commodity_aliases,
        )?
        .with_money(Money::of(journal)))
    }

    /// These prices, with `money` saying which commodities are money (see
    /// [`ReportPrices::of`]).
    #[must_use]
    pub fn with_money(self, money: Money) -> Self {
        let money = money.with_priced_codes(&self.declared_targets);
        Self { money, ..self }.noting_money()
    }

    /// These prices, noting whether any of them prices money or prices
    /// something in money.
    fn noting_money(self) -> Self {
        let reaches_money = self
            .targets
            .iter()
            .chain(&self.db.priced())
            .any(|commodity| self.is_currency(commodity));
        Self {
            reaches_money,
            ..self
        }
    }

    /// The prices of a journal with these transactions, `P` directives and
    /// commodity aliases. With no account declarations or commodity tags to
    /// read, which commodities are money is told from account names alone
    /// ([`Currencies`]); [`ReportPrices::of`] reads a whole journal.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while inferring a price.
    pub fn new(
        txns: &[Transaction],
        explicit: &(impl PriceSet + ?Sized),
        aliases: &[CommodityAlias],
    ) -> Result<Self, DecError> {
        Ok(
            Self::with_inferred(&infer_cost_prices(txns)?, explicit, aliases)
                .with_money(Money::from_names(txns)),
        )
    }

    /// [`Self::new`] from the cost-implied prices already gathered, as
    /// [`infer_cost_prices`] gives them: a projection keeps the real
    /// journal's and adds its forecast's.
    #[must_use]
    pub fn with_inferred(
        inferred: &[PriceDirective],
        explicit: &(impl PriceSet + ?Sized),
        aliases: &[CommodityAlias],
    ) -> Self {
        Self::with_inferred_layer(
            PriceLayer::all(PriceTable::from(inferred)),
            explicit,
            aliases,
        )
    }

    /// [`Self::with_inferred`] from a cost-implied layer already built: a
    /// projection's real one is built once per journal and cut at each run's
    /// cutoff ([`PriceLayer::before`]), never rebuilt.
    #[must_use]
    pub fn with_inferred_layer(
        inferred: PriceLayer,
        explicit: &(impl PriceSet + ?Sized),
        aliases: &[CommodityAlias],
    ) -> Self {
        let alias_rates = super::prices::unit_alias_directives(aliases);
        let db = PriceDb::layered(
            [
                PriceLayer::all(PriceTable::from(alias_rates.as_slice())),
                inferred,
            ]
            .into_iter()
            .chain(explicit.price_layers()),
        );
        let aliases = alias_rates
            .into_iter()
            .map(|rate| (rate.price.commodity, rate.commodity))
            .collect();
        Self {
            targets: db.targets_from(INFERRED_LAYER),
            declared_targets: db.targets_from(DECLARED_LAYER),
            db,
            aliases,
            money: Money::default(),
            reaches_money: false,
        }
        .with_money(Money::default())
    }

    /// No prices at all: what a report read as recorded needs, since it never
    /// converts anything.
    #[must_use]
    pub fn none() -> Self {
        Self {
            db: PriceDb::layered(std::iter::empty()),
            targets: BTreeSet::new(),
            declared_targets: BTreeSet::new(),
            aliases: BTreeMap::new(),
            money: Money::default(),
            reaches_money: false,
        }
    }

    /// The price database itself.
    #[must_use]
    pub fn db(&self) -> &PriceDb {
        &self.db
    }

    /// The commodity a report with no single target groups its accounts
    /// against: the one most things are priced in.
    #[must_use]
    pub fn base_commodity(&self) -> Option<&Commodity> {
        self.db.base_commodity()
    }

    /// What one unit of `from` is worth in `to` at `as_of` (`1` for
    /// `from == to`), by the route a converted report takes, with the
    /// cost-implied prices the route used ([`ReportMeta::from_costs`]).
    /// `None` when nothing connects them.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while combining a chain.
    pub fn rate(
        &self,
        from: &Commodity,
        to: &Commodity,
        as_of: &str,
    ) -> Result<Option<(Dec, Vec<FromCost>)>, DecError> {
        if from == to {
            return Ok(Some((Dec::new(1, 0), Vec::new())));
        }
        Ok(self.db.route(from, to, as_of)?.map(|route| {
            let used = route
                .used
                .into_iter()
                .filter(|used| used.layer == INFERRED_LAYER)
                .map(from_cost)
                .collect();
            (route.rate, used)
        }))
    }

    /// Every commodity something is priced in by a market price (a `P`
    /// directive or a cost): the candidates a Show in list is drawn from.
    #[must_use]
    pub fn targets(&self) -> &BTreeSet<Commodity> {
        &self.targets
    }

    /// Whether `commodity` is money in this journal: [`Money`], or a currency
    /// code a `P` directive prices something in.
    pub(crate) fn is_currency(&self, commodity: &Commodity) -> bool {
        self.money.is_money(commodity)
    }
}

/// A balance as net worth reads it ([`Converter::worth`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetWorthFigure {
    /// The figure: what was kept or valued, zeros dropped.
    pub amount: MixedAmount,
    /// Whether some non-zero amount in the balance was kept or valued.
    pub counted: bool,
    /// Whether some non-zero amount in the balance was left out.
    pub left_out: bool,
}

/// One commodity's conversion at one date, once resolved.
#[derive(Debug, Clone)]
struct Rate {
    target: Commodity,
    rate: Dec,
}

/// Applies a [`Conversion`] to postings and balances, remembering every rate
/// it resolved (one route per commodity and date, however many postings ask)
/// and what it could not convert.
#[derive(Debug)]
pub struct Converter<'a> {
    conversion: &'a Conversion,
    prices: &'a ReportPrices,
    /// Resolved rates by date, then commodity; `None` where nothing reaches.
    rates: HashMap<String, HashMap<Commodity, Option<Rate>>>,
    unpriced: BTreeSet<Commodity>,
    from_costs: BTreeSet<FromCost>,
    /// How many market-valued amounts came out in each commodity.
    valued_into: BTreeMap<Commodity, usize>,
    /// As recorded and at cost: every commodity a figure came out in, so a
    /// report in one commodity can still name it as its base.
    recorded_in: BTreeSet<Commodity>,
    /// Net worth's reading of each commodity, by date then commodity
    /// ([`Converter::worth`]).
    worths: HashMap<String, HashMap<Commodity, Worth>>,
}

/// How net worth reads one commodity at one date ([`Converter::worth`]).
#[derive(Debug, Clone)]
enum Worth {
    /// As itself: a currency, or the target.
    Keep,
    /// Converted.
    Convert(Rate),
    /// Left out: nothing prices it into a currency.
    LeaveOut,
}

impl<'a> Converter<'a> {
    /// A converter for `conversion` over `prices`.
    #[must_use]
    pub fn new(conversion: &'a Conversion, prices: &'a ReportPrices) -> Self {
        Self {
            conversion,
            prices,
            rates: HashMap::new(),
            unpriced: BTreeSet::new(),
            from_costs: BTreeSet::new(),
            valued_into: BTreeMap::new(),
            recorded_in: BTreeSet::new(),
            worths: HashMap::new(),
        }
    }

    /// Another for the same conversion and prices, with nothing noted yet: what
    /// it reads isn't this one's to report.
    #[must_use]
    pub(crate) fn afresh(&self) -> Self {
        Self::new(self.conversion, self.prices)
    }

    /// The conversion being applied.
    #[must_use]
    pub fn conversion(&self) -> &'a Conversion {
        self.conversion
    }

    /// Whether `posting` has an amount the filter keeps — whether it reaches
    /// the report at all. A posting is always kept when nothing is filtered,
    /// so an account with only zero postings still has its slot.
    #[must_use]
    pub fn keeps(&self, posting: &Posting) -> bool {
        self.conversion.filter.is_all()
            || posting
                .amounts
                .iter()
                .any(|amount| self.conversion.filter.keeps(&amount.commodity))
    }

    /// Add the kept amounts of `posting` into `into`, at cost when asked,
    /// UNVALUED: what a balance accumulates before it is valued at its date
    /// ([`Converter::balance`]).
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn recorded(&self, posting: &Posting, into: &mut MixedAmount) -> Result<(), DecError> {
        kept_amounts(self.conversion, posting, |commodity, quantity| {
            into.accumulate(commodity, quantity)
        })
    }

    /// Add the kept amounts of `posting`, dated `date`, into `into`, each
    /// valued at `date`: a flow, hledger's `--value=then`.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn flow(
        &mut self,
        posting: &Posting,
        date: &str,
        into: &mut MixedAmount,
    ) -> Result<(), DecError> {
        if self.conversion.show_in == ShowIn::AsRecorded {
            let recorded_in = &mut self.recorded_in;
            return kept_amounts(self.conversion, posting, |commodity, quantity| {
                note_recorded(recorded_in, commodity, quantity);
                into.accumulate(commodity, quantity)
            });
        }
        kept_amounts(self.conversion, posting, |commodity, quantity| {
            self.value_into(commodity, quantity, date, into)
        })
    }

    /// `balance`, valued at `as_of`, the commodities nothing converts kept as
    /// they are, zeros dropped. As recorded, `balance` itself.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn balance(&mut self, balance: &MixedAmount, as_of: &str) -> Result<MixedAmount, DecError> {
        let mut out = MixedAmount::new();
        if self.conversion.show_in == ShowIn::AsRecorded {
            out = balance.clone();
            for (commodity, quantity) in out.iter() {
                note_recorded(&mut self.recorded_in, commodity, *quantity);
            }
        } else {
            for (commodity, quantity) in balance.iter() {
                self.value_into(commodity, *quantity, as_of, &mut out)?;
            }
        }
        out.drop_zeros();
        Ok(out)
    }

    /// `amount` with the filter applied and valued at `as_of` — a budget goal,
    /// which has no cost to apply.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn goal(&mut self, amount: &MixedAmount, as_of: &str) -> Result<MixedAmount, DecError> {
        let mut kept = MixedAmount::new();
        for (commodity, quantity) in amount.iter() {
            if self.conversion.filter.keeps(commodity) {
                kept.accumulate(commodity, *quantity)?;
            }
        }
        self.balance(&kept, as_of)
    }

    /// `balance` as net worth reads it at `as_of`: always valued, each
    /// commodity as the module doc says, and anything no price reaches left
    /// out and named in [`ReportMeta::unpriced`]. Zeros dropped.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn worth(
        &mut self,
        balance: &MixedAmount,
        as_of: &str,
    ) -> Result<NetWorthFigure, DecError> {
        let mut out = MixedAmount::new();
        let (mut counted, mut left_out) = (false, false);
        for (commodity, quantity) in balance.iter() {
            if quantity.is_zero() {
                continue;
            }
            if !self.worths.contains_key(as_of) {
                self.worths.insert(as_of.to_string(), HashMap::new());
            }
            let by_commodity = self.worths.get_mut(as_of).expect("inserted above");
            if !by_commodity.contains_key(commodity) {
                let worth = resolve_worth(
                    self.prices,
                    self.conversion,
                    commodity,
                    as_of,
                    &mut self.unpriced,
                    &mut self.from_costs,
                )?;
                by_commodity.insert(commodity.clone(), worth);
            }
            match &by_commodity[commodity] {
                Worth::Keep => {
                    counted = true;
                    out.accumulate(commodity, *quantity)?;
                }
                Worth::Convert(rate) => {
                    counted = true;
                    out.accumulate(&rate.target, mul_raw(*quantity, rate.rate)?)?;
                }
                Worth::LeaveOut => left_out = true,
            }
        }
        out.drop_zeros();
        Ok(NetWorthFigure {
            amount: out,
            counted,
            left_out,
        })
    }

    /// Name `commodity` in [`ReportMeta::unpriced`]: a report that draws one
    /// commodity (a flow diagram) leaves the others out.
    pub fn note_left_out(&mut self, commodity: &Commodity) {
        if !self.unpriced.contains(commodity) {
            self.unpriced.insert(commodity.clone());
        }
    }

    /// The one commodity the report is shown in, when there is one: the
    /// `valueIn` target, or under market value (where each commodity goes to
    /// the commodity of its own latest price) the commodity most of the
    /// valued amounts so far came out in, ties to the lexically first. As
    /// recorded and at cost, which keep every commodity apart, it is the
    /// commodity every figure so far came out in when there is only one (a
    /// book kept in dollars alone), else `None`.
    #[must_use]
    pub fn shown_in(&self) -> Option<Commodity> {
        match &self.conversion.show_in {
            ShowIn::In(target) => Some(target.clone()),
            ShowIn::Market => self
                .valued_into
                .iter()
                .max_by_key(|&(commodity, count)| (*count, std::cmp::Reverse(commodity)))
                .map(|(commodity, _)| commodity.clone()),
            ShowIn::AsRecorded => match (self.recorded_in.first(), self.recorded_in.len()) {
                (Some(only), 1) => Some(only.clone()),
                _ => None,
            },
        }
    }

    /// What the conversion could not convert, and the cost-implied prices it
    /// used, so far.
    #[must_use]
    pub fn meta(&self) -> ReportMeta {
        ReportMeta {
            unpriced: self.unpriced.iter().cloned().collect(),
            from_costs: self.from_costs.iter().cloned().collect(),
        }
    }

    /// Add `quantity` of `commodity`, valued at `as_of`, into `into`.
    fn value_into(
        &mut self,
        commodity: &Commodity,
        quantity: Dec,
        as_of: &str,
        into: &mut MixedAmount,
    ) -> Result<(), DecError> {
        if quantity.is_zero() {
            // Nothing to value: a closed position is not an unpriced one.
            return into.accumulate(commodity, quantity);
        }
        let target = match &self.conversion.show_in {
            ShowIn::AsRecorded => return into.accumulate(commodity, quantity),
            ShowIn::In(target) if target == commodity => {
                return into.accumulate(commodity, quantity);
            }
            ShowIn::In(target) => Some(target),
            ShowIn::Market => None,
        };
        if !self.rates.contains_key(as_of) {
            self.rates.insert(as_of.to_string(), HashMap::new());
        }
        let by_commodity = self.rates.get_mut(as_of).expect("inserted above");
        if !by_commodity.contains_key(commodity) {
            let rate = resolve(
                self.prices,
                target,
                commodity,
                as_of,
                &mut self.unpriced,
                &mut self.from_costs,
            )?;
            by_commodity.insert(commodity.clone(), rate);
        }
        let (shown, quantity) = match &by_commodity[commodity] {
            Some(rate) => (&rate.target, mul_raw(quantity, rate.rate)?),
            None => (commodity, quantity),
        };
        match self.valued_into.get_mut(shown) {
            Some(count) => *count += 1,
            None => {
                self.valued_into.insert(shown.clone(), 1);
            }
        }
        into.accumulate(shown, quantity)
    }
}

/// `commodity`'s rate at `as_of` into `target`, or, with no target, its
/// market value ([`market_rate`]). Records what could not be reached, and
/// every cost-implied price a route used.
fn resolve(
    prices: &ReportPrices,
    target: Option<&Commodity>,
    commodity: &Commodity,
    as_of: &str,
    unpriced: &mut BTreeSet<Commodity>,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Option<Rate>, DecError> {
    let Some(target) = target else {
        return Ok(match market_rate(prices, commodity, as_of, from_costs)? {
            Market::Valued(rate) => Some(rate),
            Market::Money => None,
            Market::Unpriced => {
                unpriced.insert(commodity.clone());
                None
            }
        });
    };
    match route_to(prices, commodity, target, as_of, from_costs)? {
        Some(rate) => Ok(Some(rate)),
        None => {
            unpriced.insert(commodity.clone());
            Ok(None)
        }
    }
}

/// How net worth reads `commodity` at `as_of` under `conversion` (see the
/// module doc). Records what it leaves out, and every cost-implied price a
/// route used.
fn resolve_worth(
    prices: &ReportPrices,
    conversion: &Conversion,
    commodity: &Commodity,
    as_of: &str,
    unpriced: &mut BTreeSet<Commodity>,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Worth, DecError> {
    let worth = match &conversion.show_in {
        ShowIn::In(target) if target == commodity => return Ok(Worth::Keep),
        ShowIn::In(target) => match route_to(prices, commodity, target, as_of, from_costs)? {
            Some(rate) => Worth::Convert(rate),
            None => Worth::LeaveOut,
        },
        // Nothing is priced at all: nothing to value against.
        _ if prices.targets.is_empty() => Worth::Keep,
        _ if conversion.at_cost && prices.is_currency(commodity) => Worth::Keep,
        _ => match market_rate(prices, commodity, as_of, from_costs)? {
            Market::Valued(rate) => Worth::Convert(rate),
            Market::Money => Worth::Keep,
            Market::Unpriced => Worth::LeaveOut,
        },
    };
    if matches!(worth, Worth::LeaveOut) {
        unpriced.insert(commodity.clone());
    }
    Ok(worth)
}

/// What market value makes of one commodity at one date ([`market_rate`]).
#[derive(Debug)]
enum Market {
    /// Valued at this rate.
    Valued(Rate),
    /// Money with no price into other money: it stays as it is.
    Money,
    /// Not money, and nothing prices it.
    Unpriced,
}

/// Market value: what `commodity` is worth at `as_of`, the one rule every
/// report's market value reads (see the module doc). Money is valued by its
/// own `P` prices into other money, as hledger's `-V` values it (before any
/// `P` directive is in effect, by its own cost-implied price, as
/// `--infer-market-prices` does), and never into something that is not
/// money. Anything else is valued in money only ([`in_money`]): a share is
/// never valued in another share. Records every cost-implied price it reads.
fn market_rate(
    prices: &ReportPrices,
    commodity: &Commodity,
    as_of: &str,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Market, DecError> {
    let money = |c: &Commodity| prices.is_currency(c);
    if money(commodity) {
        let layer = if prices.db.any_by(as_of, DECLARED_LAYER) {
            DECLARED_LAYER
        } else {
            INFERRED_LAYER
        };
        let Some(price) = prices.db.latest_from_where(commodity, as_of, layer, money) else {
            return Ok(Market::Money);
        };
        return Ok(
            route_to(prices, commodity, &price.target, as_of, from_costs)?
                .map_or(Market::Money, Market::Valued),
        );
    }
    let valued = if prices.reaches_money {
        in_money(prices, commodity, as_of, from_costs, &mut Vec::new())?
    } else {
        // No price touches money, so there is none to value in: each
        // commodity in its own latest price, as `-V` reads it (and as Show in
        // offers whatever such a book's prices reach).
        match latest_own(prices, commodity, as_of, |_| true) {
            Some(price) => route_to(prices, commodity, &price.target, as_of, from_costs)?,
            None => None,
        }
    };
    Ok(valued.map_or(Market::Unpriced, Market::Valued))
}

/// What `commodity`, which is not money, is worth in money at `as_of`, by the
/// module doc's steps: its own latest price (declared before cost-implied),
/// else a cost written on the other leg read backwards. A latest price in
/// another share (a swap's `-10 AAPL @@ 5 GOOG` prices AAPL in GOOG) leads to
/// the money that share is worth, reached by `-X`'s route; when that share
/// reaches no money, `commodity`'s own latest price in money stands instead.
/// A cost read backwards values `commodity` in the money it is written in,
/// or else in the money the share it is written in is worth, by the same
/// route (the swap's GOOG through the AAPL it cost). `None` when nothing
/// reaches money. `path` holds the commodities whose price led here, so
/// shares priced in each other end.
fn in_money(
    prices: &ReportPrices,
    commodity: &Commodity,
    as_of: &str,
    from_costs: &mut BTreeSet<FromCost>,
    path: &mut Vec<Commodity>,
) -> Result<Option<Rate>, DecError> {
    let money = |c: &Commodity| prices.is_currency(c);
    if let Some(price) = latest_own(prices, commodity, as_of, |_| true) {
        let target = if money(&price.target) {
            Some(price.target)
        } else {
            money_of(prices, commodity, &price.target, as_of, path)?
        };
        if let Some(target) = target
            && let Some(rate) = route_to(prices, commodity, &target, as_of, from_costs)?
        {
            return Ok(Some(rate));
        }
        if let Some(price) = latest_own(prices, commodity, as_of, money)
            && let Some(rate) = route_to(prices, commodity, &price.target, as_of, from_costs)?
        {
            return Ok(Some(rate));
        }
    }
    if let Some(used) = prices
        .db
        .latest_into(commodity, as_of, INFERRED_LAYER, money)
        && let Some(rate) = reverse_rate(used.price)
    {
        let target = used.commodity.clone();
        from_costs.insert(from_cost(used));
        return Ok(Some(Rate { target, rate }));
    }
    if let Some(used) = prices
        .db
        .latest_into(commodity, as_of, INFERRED_LAYER, |c| !money(c))
        && let Some(target) = money_of(prices, commodity, &used.commodity, as_of, path)?
    {
        return route_to(prices, commodity, &target, as_of, from_costs);
    }
    Ok(None)
}

/// The latest price of `commodity` at `as_of` whose target `target_ok`
/// accepts: a `P` directive's when there is one, else a cost's.
fn latest_own(
    prices: &ReportPrices,
    commodity: &Commodity,
    as_of: &str,
    target_ok: impl Fn(&Commodity) -> bool + Copy,
) -> Option<UsedPrice> {
    prices
        .db
        .latest_from_where(commodity, as_of, DECLARED_LAYER, target_ok)
        .or_else(|| {
            prices
                .db
                .latest_from_where(commodity, as_of, INFERRED_LAYER, target_ok)
        })
}

/// The money `share` is worth at `as_of` ([`in_money`]), where `share` is
/// what `commodity`'s latest price, or a cost read backwards, is written in.
/// `None` when it reaches no money, or when it is `commodity` itself or one
/// on `path`, whose price led here.
fn money_of(
    prices: &ReportPrices,
    commodity: &Commodity,
    share: &Commodity,
    as_of: &str,
    path: &mut Vec<Commodity>,
) -> Result<Option<Commodity>, DecError> {
    if share == commodity || path.contains(share) {
        return Ok(None);
    }
    path.push(commodity.clone());
    // Only which money: the route `commodity` then takes names its own prices.
    let reached = in_money(prices, share, as_of, &mut BTreeSet::new(), path);
    path.pop();
    Ok(reached?.map(|rate| rate.target))
}

/// `commodity`'s rate at `as_of` into `target` by [`PriceDb::route`], naming
/// every cost-implied price it took.
fn route_to(
    prices: &ReportPrices,
    commodity: &Commodity,
    target: &Commodity,
    as_of: &str,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Option<Rate>, DecError> {
    Ok(prices.db.route(commodity, target, as_of)?.map(|route| {
        from_costs.extend(
            route
                .used
                .into_iter()
                .filter(|used| used.layer == INFERRED_LAYER)
                .map(from_cost),
        );
        Rate {
            target: target.clone(),
            rate: route.rate,
        }
    }))
}

/// `used` as the banner names it: the way the route read it, so a cost
/// written on the other leg (`$-1,000.00 @ 0.005 GLD`) that valued GLD in
/// dollars reads "GLD in $", at 200.
fn from_cost(used: UsedPrice) -> FromCost {
    if used.reversed
        && let Some(price) = reverse_rate(used.price)
    {
        return FromCost {
            commodity: used.target,
            target: used.commodity,
            date: used.date,
            price,
        };
    }
    FromCost {
        commodity: used.commodity,
        target: used.target,
        date: used.date,
        price: used.price,
    }
}

/// Remember that a figure came out in `commodity`, unless it is zero (a closed
/// position shows nothing).
fn note_recorded(recorded_in: &mut BTreeSet<Commodity>, commodity: &Commodity, quantity: Dec) {
    if !quantity.is_zero() && !recorded_in.contains(commodity) {
        recorded_in.insert(commodity.clone());
    }
}

/// Hand each amount of `posting` the filter keeps to `each`, at cost when
/// `conversion.at_cost` — exactly the amounts `aggregate::add_posting` sums,
/// minus the filtered ones.
fn kept_amounts(
    conversion: &Conversion,
    posting: &Posting,
    mut each: impl FnMut(&Commodity, Dec) -> Result<(), DecError>,
) -> Result<(), DecError> {
    if conversion.at_cost {
        for amount in posting.amounts_at_cost() {
            if conversion.filter.keeps(&amount.commodity) {
                let (commodity, quantity) = amount.at_cost_basis()?;
                each(commodity, quantity)?;
            }
        }
    } else {
        for amount in &posting.amounts {
            if conversion.filter.keeps(&amount.commodity) {
                each(&amount.commodity, amount.quantity)?;
            }
        }
    }
    Ok(())
}

/// The commodities a report's postings mention, gathered as the report reads
/// them: what [`ReportCommodities`] is made from.
#[derive(Debug, Clone, Default)]
pub struct CommodityTally {
    /// Amounts per commodity, before any filter or conversion.
    counts: BTreeMap<Commodity, usize>,
    /// What the kept amounts are in once at cost: what gets converted.
    held: BTreeSet<Commodity>,
    /// Whether a kept amount carries a cost.
    has_costs: bool,
}

impl CommodityTally {
    /// Count `posting`'s amounts in.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while costing an amount.
    pub fn note(&mut self, posting: &Posting, conversion: &Conversion) -> Result<(), DecError> {
        self.note_costs(posting, conversion, true)
    }

    /// Count `posting`'s amounts in, for a posting the report takes at cost
    /// whatever the choice (a cash flow statement's non-cash lines): its costs
    /// can't make At cost change anything, so they don't offer it.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while costing an amount.
    pub fn note_at_cost(
        &mut self,
        posting: &Posting,
        conversion: &Conversion,
    ) -> Result<(), DecError> {
        self.note_costs(posting, conversion, false)
    }

    fn note_costs(
        &mut self,
        posting: &Posting,
        conversion: &Conversion,
        costs_count: bool,
    ) -> Result<(), DecError> {
        for amount in &posting.amounts {
            match self.counts.get_mut(&amount.commodity) {
                Some(count) => *count += 1,
                None => {
                    self.counts.insert(amount.commodity.clone(), 1);
                }
            }
            if costs_count
                && !self.has_costs
                && conversion.filter.keeps(&amount.commodity)
                && amount.effective_cost().is_some()
            {
                self.has_costs = true;
            }
        }
        kept_amounts(conversion, posting, |commodity, _| {
            if !self.held.contains(commodity) {
                self.held.insert(commodity.clone());
            }
            Ok(())
        })
    }

    /// Every commodity counted, most amounts first, ties lexical.
    #[must_use]
    pub fn present(&self) -> Vec<Commodity> {
        let mut ranked: Vec<(&Commodity, usize)> =
            self.counts.iter().map(|(c, n)| (c, *n)).collect();
        ranked.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        ranked.into_iter().map(|(c, _)| c.clone()).collect()
    }

    /// What the report converts: the kept amounts' commodities, at cost when
    /// asked.
    #[must_use]
    pub fn held(&self) -> &BTreeSet<Commodity> {
        &self.held
    }

    /// Whether `valueIn = target` converts something this report holds at one
    /// of `dates` — the admission test for a requested target. Vacuously true
    /// when the report holds nothing.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn admits(
        &self,
        target: &Commodity,
        prices: &ReportPrices,
        dates: &[&str],
    ) -> Result<bool, DecError> {
        if self.held.is_empty() {
            return Ok(true);
        }
        for date in dates {
            if priced_count(&self.held, target, &prices.db, date)? > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The commodities block of a report read under `conversion`, with `dates`
    /// the dates it values at: see [`ReportCommodities`].
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn commodities(
        &self,
        prices: &ReportPrices,
        dates: &[&str],
    ) -> Result<ReportCommodities, DecError> {
        let present = self.present();
        // Whatever something is priced in, and the money the report holds
        // before any filter: a dollar book with euro cash and `P EUR $1.10`
        // lines can be shown in euros, read through those rates backwards,
        // whichever commodities Include keeps.
        let reachable: BTreeSet<Commodity> = prices
            .targets
            .iter()
            .chain(present.iter().filter(|held| prices.is_currency(held)))
            .cloned()
            .collect();
        let mut candidates = prices.db.connected_targets(&self.held, &reachable);
        if let [only] = self.held.iter().collect::<Vec<_>>().as_slice() {
            candidates.extend(
                prices
                    .aliases
                    .iter()
                    .filter(|(_, canonical)| canonical == only)
                    .map(|(alias, _)| alias.clone()),
            );
        }
        let mut show_in = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if self.admits(&candidate, prices, dates)? {
                show_in.push(candidate);
            }
        }
        // Showing a portfolio in GLD or AAPL means nothing, even when a cost
        // written in shares makes it reachable. So when money is on offer,
        // offer only money, and a unit of what the report holds; a book with
        // no money at all keeps whatever its prices reach.
        if show_in
            .iter()
            .any(|candidate| prices.is_currency(candidate))
        {
            show_in.retain(|candidate| {
                prices.is_currency(candidate) || prices.aliases.contains_key(candidate)
            });
        }
        let rank = |commodity: &Commodity| {
            (
                std::cmp::Reverse(self.counts.get(commodity).copied().unwrap_or(0)),
                prices
                    .db
                    .base_candidates()
                    .iter()
                    .position(|target| target == commodity)
                    .unwrap_or(usize::MAX),
            )
        };
        show_in.sort_by_key(|commodity| rank(commodity));
        Ok(ReportCommodities {
            present,
            show_in,
            has_costs: self.has_costs,
        })
    }
}

/// What a report can be filtered by and shown in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReportCommodities {
    /// Every commodity in the report before any filter or conversion, most
    /// used first (ties lexical).
    pub present: Vec<Commodity>,
    /// The commodities it can be shown in: each priced-in by some market
    /// price or money the report holds, reachable from another commodity the
    /// report keeps, and converting something at a date the report values
    /// at. When any of those is money
    /// ([`Money`]), only money is offered, never a security. A unit alias is
    /// offered only when the report keeps exactly the one commodity it is a
    /// unit of. Most used first, then most priced-in.
    pub show_in: Vec<Commodity>,
    /// Whether a kept amount carries a cost, so at cost means something.
    pub has_costs: bool,
}

/// A report converted by a [`Conversion`], with its [`ReportCommodities`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted<T> {
    /// The report.
    pub report: T,
    /// What it can be filtered by and shown in.
    pub commodities: ReportCommodities,
}

/// [`ReportError::Unconvertible`] unless `tally` admits the conversion's
/// target at one of `dates`.
///
/// # Errors
/// [`ReportError::Unconvertible`] for a target nothing converts into;
/// [`ReportError::Decimal`] on overflow.
pub(crate) fn admit(
    tally: &CommodityTally,
    conversion: &Conversion,
    prices: &ReportPrices,
    dates: &[&str],
) -> Result<(), ReportError> {
    match conversion.target() {
        Some(target) if !tally.admits(target, prices, dates)? => {
            Err(ReportError::Unconvertible(target.clone()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{amount, price, txn};
    use super::*;
    use crate::model::{Cost, CostKind};

    fn c(symbol: &str) -> Commodity {
        Commodity(symbol.to_string())
    }

    fn costed(
        commodity: &str,
        mantissa: i128,
        places: u32,
        cost: crate::model::Amount,
    ) -> crate::model::Amount {
        let mut written = amount(commodity, mantissa, places);
        written.cost = Some(Box::new(Cost {
            kind: CostKind::Total,
            amount: cost,
            inferred: false,
        }));
        written
    }

    /// Euros bought with dollars at a cost, a declared euro price, and a
    /// dollar price in rupees.
    fn journal() -> (Vec<Transaction>, Vec<crate::model::PriceDirective>) {
        let txns = vec![
            txn(
                1,
                "2026-02-10",
                vec![
                    (
                        "assets:bank:eur",
                        vec![costed("EUR", 100_000, 2, amount("USD", 109_000, 2))],
                    ),
                    ("assets:bank:usd", vec![amount("USD", -109_000, 2)]),
                ],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    ("assets:pts", vec![amount("PTS", 500, 0)]),
                    ("income:rewards", vec![amount("PTS", -500, 0)]),
                ],
            ),
        ];
        let prices = vec![
            price("2026-01-01", "USD", amount("INR", 8300, 2)),
            price("2026-06-30", "EUR", amount("USD", 110, 2)),
        ];
        (txns, prices)
    }

    fn prices() -> ReportPrices {
        let (txns, explicit) = journal();
        ReportPrices::new(&txns, &explicit, &[]).expect("prices")
    }

    fn ma(entries: &[(&str, i128, u32)]) -> MixedAmount {
        entries
            .iter()
            .fold(MixedAmount::new(), |mut acc, (c, m, p)| {
                acc.accumulate(&Commodity((*c).to_string()), Dec::new(*m, *p))
                    .expect("no overflow");
                acc
            })
    }

    #[test]
    fn filters_keep_or_drop_by_the_amounts_own_commodity() {
        let only = CommodityFilter::Only(BTreeSet::from([c("EUR")]));
        assert!(only.keeps(&c("EUR")));
        assert!(!only.keeps(&c("USD")));
        let except = CommodityFilter::Except(BTreeSet::from([c("EUR")]));
        assert!(!except.keeps(&c("EUR")));
        assert!(except.keeps(&c("USD")));
        assert!(CommodityFilter::Except(BTreeSet::new()).is_all());
        assert!(Conversion::default().is_identity());
    }

    #[test]
    fn a_cost_implied_price_converts_and_is_named() {
        let prices = prices();
        let conversion = Conversion {
            show_in: ShowIn::In(c("USD")),
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        // Before the declared euro price, only the purchase prices euros.
        let valued = converter
            .balance(&ma(&[("EUR", 10_000, 2)]), "2026-03-31")
            .expect("valued");
        assert_eq!(valued, ma(&[("USD", 1_090_000, 4)]));
        assert_eq!(
            converter.meta().from_costs,
            vec![FromCost {
                commodity: c("EUR"),
                target: c("USD"),
                date: "2026-02-10".to_string(),
                price: Dec::new(109, 2),
            }]
        );
    }

    #[test]
    fn a_declared_price_wins_and_is_not_named() {
        let prices = prices();
        let conversion = Conversion {
            show_in: ShowIn::In(c("USD")),
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("EUR", 10_000, 2)]), "2026-07-01")
            .expect("valued");
        assert_eq!(valued, ma(&[("USD", 1_100_000, 4)]));
        assert!(converter.meta().from_costs.is_empty());
    }

    #[test]
    fn what_no_price_reaches_stays_and_is_listed() {
        let prices = prices();
        let conversion = Conversion {
            show_in: ShowIn::In(c("INR")),
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("PTS", 500, 0), ("USD", 100, 0)]), "2026-07-01")
            .expect("valued");
        assert_eq!(valued, ma(&[("INR", 830_000, 2), ("PTS", 500, 0)]));
        assert_eq!(converter.meta().unpriced, vec![c("PTS")]);
    }

    /// [`prices`], with rupees kept in a bank (so they are money here) and
    /// these transactions besides.
    fn market_prices(more: Vec<Transaction>) -> ReportPrices {
        let (mut txns, explicit) = journal();
        txns.push(txn(
            10,
            "2026-01-05",
            vec![
                ("assets:bank:inr", vec![amount("INR", 5_000, 2)]),
                ("income:salary", vec![amount("INR", -5_000, 2)]),
            ],
        ));
        txns.extend(more);
        ReportPrices::new(&txns, &explicit, &[]).expect("prices")
    }

    fn market() -> Conversion {
        Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        }
    }

    #[test]
    fn market_values_money_in_its_own_price_and_no_further() {
        let prices = market_prices(Vec::new());
        let conversion = market();
        let mut converter = Converter::new(&conversion, &prices);
        // EUR → USD (its own P), not on to INR; USD → INR; INR has no price but
        // is money, so it stays and is not "unpriced"; PTS is neither.
        let valued = converter
            .balance(
                &ma(&[("EUR", 100, 0), ("USD", 1, 0), ("INR", 5, 0), ("PTS", 2, 0)]),
                "2026-07-01",
            )
            .expect("valued");
        assert_eq!(
            valued,
            ma(&[("USD", 11_000, 2), ("INR", 8_800, 2), ("PTS", 2, 0)])
        );
        assert_eq!(converter.meta().unpriced, vec![c("PTS")]);
    }

    #[test]
    fn market_leaves_money_with_no_p_price_of_its_own_as_it_is() {
        // Before 2026-06-30 the euro has only its cost-implied price, and a
        // `P` line (the dollar's) is in effect, so -V leaves it as it is.
        let prices = market_prices(Vec::new());
        let conversion = market();
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("EUR", 100, 0)]), "2026-03-31")
            .expect("valued");
        assert_eq!(valued, ma(&[("EUR", 100, 0)]));
        assert!(converter.meta().unpriced.is_empty());
    }

    #[test]
    fn market_values_a_holding_with_no_p_price_at_its_purchase_price() {
        let prices = market_prices(vec![txn(
            11,
            "2026-05-01",
            vec![
                (
                    "assets:broker",
                    vec![costed("VTI", 5, 0, amount("USD", 125_000, 2))],
                ),
                ("assets:bank:usd", vec![amount("USD", -125_000, 2)]),
            ],
        )]);
        let conversion = market();
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("VTI", 5, 0)]), "2026-07-01")
            .expect("valued");
        assert_eq!(valued, ma(&[("USD", 125_000, 2)]));
        assert_eq!(
            converter.meta().from_costs,
            vec![FromCost {
                commodity: c("VTI"),
                target: c("USD"),
                date: "2026-05-01".to_string(),
                price: Dec::new(25_000, 2),
            }]
        );
        // Before the purchase, nothing prices it.
        let mut before = Converter::new(&conversion, &prices);
        before
            .balance(&ma(&[("VTI", 5, 0)]), "2026-04-30")
            .expect("valued");
        assert_eq!(before.meta().unpriced, vec![c("VTI")]);
    }

    #[test]
    fn market_reads_a_cost_on_the_other_leg_backwards_and_keeps_the_money() {
        // `USD -1,000.00 @ 0.005 GLD` prices the dollars in GLD. Market value
        // never values money in GLD; it reads the price backwards for the GLD:
        // $200 a share, named as GLD in USD.
        let gift = |commodity: &str, mantissa: i128, places: u32| {
            let mut leg = amount(commodity, mantissa, places);
            leg.cost = Some(Box::new(Cost {
                kind: CostKind::Unit,
                amount: amount("GLD", 5, 3),
                inferred: false,
            }));
            leg
        };
        let prices = market_prices(vec![txn(
            11,
            "2025-08-20",
            vec![
                ("assets:gld", vec![amount("GLD", 5, 0)]),
                ("equity:gift", vec![gift("USD", -100_000, 2)]),
            ],
        )]);
        let conversion = market();
        let mut converter = Converter::new(&conversion, &prices);
        let gld = converter
            .balance(&ma(&[("GLD", 5, 0)]), "2025-12-31")
            .expect("valued");
        assert_eq!(gld, ma(&[("USD", 1_000, 0)]));
        let dollars = converter
            .balance(&ma(&[("USD", -100_000, 2)]), "2025-12-31")
            .expect("valued");
        assert_eq!(dollars, ma(&[("USD", -100_000, 2)]));
        assert_eq!(
            converter.meta().from_costs,
            vec![FromCost {
                commodity: c("GLD"),
                target: c("USD"),
                date: "2025-08-20".to_string(),
                price: Dec::new(200, 0),
            }]
        );
        assert!(converter.meta().unpriced.is_empty());
    }

    #[test]
    fn at_cost_then_converts_and_the_filter_reads_the_original_commodity() {
        let (txns, _) = journal();
        let prices = prices();
        let eur_posting = &txns[0].postings[0];
        let conversion = Conversion {
            filter: CommodityFilter::Only(BTreeSet::from([c("EUR")])),
            at_cost: true,
            show_in: ShowIn::In(c("INR")),
        };
        let mut converter = Converter::new(&conversion, &prices);
        let mut flow = MixedAmount::new();
        converter
            .flow(eur_posting, "2026-02-10", &mut flow)
            .expect("flow");
        // €1,000 at its $1,090 cost, then $ → ₹83.
        assert_eq!(flow, ma(&[("INR", 904_700_000, 4)]));
        let mut dollars = MixedAmount::new();
        converter
            .flow(&txns[0].postings[1], "2026-02-10", &mut dollars)
            .expect("flow");
        assert!(dollars.is_empty(), "the dollar leg is filtered out");
    }

    #[test]
    fn the_tally_ranks_offers_targets_and_admits() {
        let (txns, _) = journal();
        let prices = prices();
        let conversion = Conversion::default();
        let mut tally = CommodityTally::default();
        for posting in txns.iter().flat_map(|txn| &txn.postings) {
            tally.note(posting, &conversion).expect("noted");
        }
        let block = tally.commodities(&prices, &["2026-07-01"]).expect("block");
        assert_eq!(block.present, vec![c("PTS"), c("EUR"), c("USD")]);
        assert!(block.has_costs);
        // Rupees are a price target. Nothing is priced in euros, but they are
        // money the report holds, reached through the euro price backwards.
        assert_eq!(block.show_in, vec![c("USD"), c("EUR"), c("INR")]);
        assert!(
            tally
                .admits(&c("INR"), &prices, &["2026-07-01"])
                .expect("ok")
        );
        assert!(
            !tally
                .admits(&c("GBP"), &prices, &["2026-07-01"])
                .expect("ok")
        );
    }

    /// The Show in list of `text`'s postings, read as recorded on 2026-07-01.
    fn offered(text: &str) -> Vec<Commodity> {
        let journal = crate::parse_journal(text, "offer.journal").expect("parses");
        let prices = ReportPrices::of(&journal).expect("prices");
        let mut tally = CommodityTally::default();
        for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
            tally.note(posting, &Conversion::default()).expect("noted");
        }
        tally
            .commodities(&prices, &["2026-07-01"])
            .expect("block")
            .show_in
    }

    /// A share swap writes a cost in shares, which makes GOOG a price target
    /// AAPL reaches. Shown in GOOG means nothing next to dollars, so only the
    /// money is offered; a book with no money keeps the shares on offer.
    #[test]
    fn show_in_offers_money_and_never_a_security_beside_it() {
        let swap = "\
2026-02-01 buy
    assets:broker      10 AAPL @ $150.00
    assets:bank

2026-03-01 merger
    assets:broker      -10 AAPL @@ 5 GOOG
    assets:broker      5 GOOG
";
        let with_money =
            format!("account assets:bank ; type: C\naccount assets:broker ; type: A\n\n{swap}");
        assert_eq!(offered(&with_money), vec![c("$")]);

        let shares_only = "\
2026-03-01 merger
    assets:broker      -10 AAPL @@ 5 GOOG
    assets:broker      5 GOOG
";
        assert_eq!(offered(shares_only), vec![c("GOOG")]);
    }

    #[test]
    fn an_alias_is_offered_only_for_its_own_commodity() {
        let txns = vec![txn(
            1,
            "2026-03-10",
            vec![
                ("expenses:ai", vec![amount("TOK", 120_000, 0)]),
                ("liabilities:card", vec![amount("TOK", -120_000, 0)]),
            ],
        )];
        let aliases = [CommodityAlias {
            commodity: c("TOK"),
            symbol: "kTOK".to_string(),
            quantity: Some(Dec::new(1, 3)),
        }];
        let prices =
            ReportPrices::new(&txns, &Vec::<crate::model::PriceDirective>::new(), &aliases)
                .expect("prices");
        let mut tally = CommodityTally::default();
        for posting in &txns[0].postings {
            tally.note(posting, &Conversion::default()).expect("noted");
        }
        let block = tally.commodities(&prices, &["2026-07-01"]).expect("block");
        assert_eq!(block.show_in, vec![c("kTOK")]);
        let conversion = Conversion {
            show_in: ShowIn::In(c("kTOK")),
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("TOK", 320_000, 0)]), "2026-07-01")
            .expect("valued");
        assert_eq!(valued, ma(&[("kTOK", 320_000, 3)]));
        assert!(
            converter.meta().from_costs.is_empty(),
            "an alias is no price"
        );
    }
}
