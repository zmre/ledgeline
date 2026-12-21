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
//! 3. **Show in** ([`ShowIn`]): as recorded, each commodity in its own latest
//!    `P` price's commodity (`-V`), or one commodity (`-X`).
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
//! `-V`'s "own latest price" reads declared `P` directives only, as hledger's
//! does: a commodity known only from a cost stays as itself under `-V` and is
//! converted only when a target is named.
//!
//! # Net worth
//!
//! Net worth always values, and never leaves an amount in a commodity no
//! price reaches ([`Converter::worth`]). Under market value each commodity is
//! valued in hledger's default valuation commodity for
//! `-V --infer-market-prices` ([`valuation_commodity`]): while any `P`
//! directive is in effect, the commodity of its own latest `P` price; before
//! the first one, of the latest price its own cost implies. (hledger's manual
//! also lists a `P` price on any date; 2.0.99 doesn't use one, and neither do
//! we.) What hledger leaves as itself is kept when it
//! is a currency (a commodity a `P` directive prices something in, or the one
//! most things are priced in, counting costs), and otherwise left out and
//! named in [`ReportMeta::unpriced`]. So a share known only from what it cost,
//! in a journal that has `P` directives, is left out under market value, as
//! `hledger bal -V --infer-market-prices` leaves it a share count; Show in
//! values it from its cost, as `-X` does.
//!
//! At cost (`-B`) keeps every currency as it is and values anything else the
//! same way. With a target (`-X`), whatever does not reach it is left out. A
//! book with no prices at all has nothing to value against and reads as
//! recorded.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::ReportError;
use super::mixed_amount::MixedAmount;
use super::prices::{
    PriceDb, PriceLayer, UsedPrice, infer_cost_prices, mul_raw, priced_count, reverse_rate,
};
use super::types::{FromCost, ReportMeta};
use crate::decimal::{Dec, DecError};
use crate::model::{Commodity, CommodityAlias, Posting, Transaction};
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
    /// Each commodity in the commodity of its latest `P` price, hledger's
    /// `-V`. A commodity with no `P` price stays as itself.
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
    /// Every commodity a `P` directive prices something in: where market
    /// value (`-V`) ends.
    declared_targets: BTreeSet<Commodity>,
    /// Each unit alias symbol, with the commodity it is a unit of.
    aliases: BTreeMap<Commodity, Commodity>,
}

impl ReportPrices {
    /// The prices of a journal with these transactions, `P` directives and
    /// commodity aliases.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while inferring a price.
    pub fn new(
        txns: &[Transaction],
        explicit: &(impl PriceSet + ?Sized),
        aliases: &[CommodityAlias],
    ) -> Result<Self, DecError> {
        let alias_rates = super::prices::unit_alias_directives(aliases);
        let inferred = infer_cost_prices(txns)?;
        let db = PriceDb::layered(
            [
                PriceLayer::all(PriceTable::from(alias_rates.as_slice())),
                PriceLayer::all(PriceTable::from(inferred.as_slice())),
            ]
            .into_iter()
            .chain(explicit.price_layers()),
        );
        let aliases = alias_rates
            .into_iter()
            .map(|rate| (rate.price.commodity, rate.commodity))
            .collect();
        Ok(Self {
            targets: db.targets_from(INFERRED_LAYER),
            declared_targets: db.targets_from(DECLARED_LAYER),
            db,
            aliases,
        })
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

    /// The commodity most things are priced in by a market price (a `P`
    /// directive or a cost), unit aliases aside: where net worth takes what has
    /// no currency price of its own.
    fn market_base(&self) -> Option<&Commodity> {
        self.db
            .base_candidates()
            .iter()
            .find(|candidate| self.targets.contains(*candidate))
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

/// `commodity`'s rate at `as_of` into `target`, or, with no target, into the
/// commodity of its latest declared price (`-V`). Records what could not be
/// reached, and every cost-implied price a route used.
fn resolve(
    prices: &ReportPrices,
    target: Option<&Commodity>,
    commodity: &Commodity,
    as_of: &str,
    unpriced: &mut BTreeSet<Commodity>,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Option<Rate>, DecError> {
    let target = match target {
        Some(target) => target.clone(),
        None => match prices.db.latest_from(commodity, as_of, DECLARED_LAYER) {
            Some(price) => price.target,
            None => {
                // A currency a `P` directive prices other things in is where
                // `-V` ends, not something it failed to convert.
                if !prices.declared_targets.contains(commodity) {
                    unpriced.insert(commodity.clone());
                }
                return Ok(None);
            }
        },
    };
    match prices.db.route(commodity, &target, as_of)? {
        Some(route) => {
            from_costs.extend(
                route
                    .used
                    .into_iter()
                    .filter(|used| used.layer == INFERRED_LAYER)
                    .map(from_cost),
            );
            Ok(Some(Rate {
                target,
                rate: route.rate,
            }))
        }
        None => {
            unpriced.insert(commodity.clone());
            Ok(None)
        }
    }
}

/// How net worth reads `commodity` at `as_of` under `conversion`: the steps
/// in the module doc. Records what it leaves out, and every cost-implied price
/// a route used.
fn resolve_worth(
    prices: &ReportPrices,
    conversion: &Conversion,
    commodity: &Commodity,
    as_of: &str,
    unpriced: &mut BTreeSet<Commodity>,
    from_costs: &mut BTreeSet<FromCost>,
) -> Result<Worth, DecError> {
    let mut convert = |target: &Commodity| {
        let rate = prices.db.route(commodity, target, as_of)?;
        Ok::<_, DecError>(rate.map(|route| {
            from_costs.extend(
                route
                    .used
                    .into_iter()
                    .filter(|used| used.layer == INFERRED_LAYER)
                    .map(from_cost),
            );
            Worth::Convert(Rate {
                target: target.clone(),
                rate: route.rate,
            })
        }))
    };
    if let ShowIn::In(target) = &conversion.show_in {
        if target == commodity {
            return Ok(Worth::Keep);
        }
        if let Some(worth) = convert(target)? {
            return Ok(worth);
        }
        unpriced.insert(commodity.clone());
        return Ok(Worth::LeaveOut);
    }
    // Nothing is priced at all: nothing to value against.
    if prices.targets.is_empty() {
        return Ok(Worth::Keep);
    }
    let base = prices.market_base();
    let is_currency =
        |c: &Commodity| prices.declared_targets.contains(c) || base.is_some_and(|base| base == c);
    if conversion.at_cost && is_currency(commodity) {
        return Ok(Worth::Keep);
    }
    if let Some(target) = valuation_commodity(prices, commodity, as_of)
        && let Some(worth) = convert(&target)?
    {
        return Ok(worth);
    }
    if is_currency(commodity) {
        return Ok(Worth::Keep);
    }
    unpriced.insert(commodity.clone());
    Ok(Worth::LeaveOut)
}

/// hledger's default valuation commodity for `commodity` at `as_of` under
/// `-V --infer-market-prices`, as hledger 2.0.99 picks it: while any `P`
/// directive is in effect (dated on or before `as_of`), the commodity of
/// `commodity`'s own latest `P` price, or none; before the first one, the
/// commodity of its latest cost-implied price. Either way it is a price OF
/// `commodity`: a cost written on the other leg (`$-1,000.00 @ 0.005 GLD`)
/// prices the dollars, never the GLD.
fn valuation_commodity(
    prices: &ReportPrices,
    commodity: &Commodity,
    as_of: &str,
) -> Option<Commodity> {
    let layer = if prices.db.any_by(as_of, DECLARED_LAYER) {
        DECLARED_LAYER
    } else {
        INFERRED_LAYER
    };
    prices
        .db
        .latest_from(commodity, as_of, layer)
        .map(|price| price.target)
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
        let mut candidates = prices.db.connected_targets(&self.held, &prices.targets);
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
    /// price, reachable from a commodity the report keeps, and converting
    /// something at a date the report values at. A unit alias is offered only
    /// when the report keeps exactly the one commodity it is a unit of.
    /// Most used first, then most priced-in.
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
                        "assets:eur",
                        vec![costed("EUR", 100_000, 2, amount("USD", 109_000, 2))],
                    ),
                    ("assets:usd", vec![amount("USD", -109_000, 2)]),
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

    #[test]
    fn market_values_each_commodity_in_its_own_declared_price() {
        let prices = prices();
        let conversion = Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        // EUR → USD (its own P), not on to INR; USD → INR; INR has no price but
        // is a currency things are priced in, so it is not "unpriced".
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
    fn market_ignores_a_cost_implied_price_for_the_destination() {
        // Before 2026-06-30 the euro has only its cost-implied price, so -V
        // leaves it as it is (hledger's -V reads declared prices for that).
        let prices = prices();
        let conversion = Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        };
        let mut converter = Converter::new(&conversion, &prices);
        let valued = converter
            .balance(&ma(&[("EUR", 100, 0)]), "2026-03-31")
            .expect("valued");
        assert_eq!(valued, ma(&[("EUR", 100, 0)]));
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
        // Nothing is priced in euros, so they are no target; rupees are.
        assert_eq!(block.show_in, vec![c("USD"), c("INR")]);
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
