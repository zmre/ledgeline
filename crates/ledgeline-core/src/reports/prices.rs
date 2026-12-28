//! Market-price database + valuation — port of
//! `web/src/lib/reports/prices.ts`, extended to hledger's transitive price
//! graph.
//!
//! Valuation walks the market-price GRAPH in effect at `as_of` rather than
//! looking for a single direct price, mirroring
//! `Hledger.Data.Valuation.priceLookup`: the shortest chain of *forward* prices
//! (`P`-declared or cost-inferred) from the commodity to the target, and only if
//! there is none, the shortest chain that may additionally traverse *reversed*
//! edges. Commodities from which the target is unreachable are SKIPPED (never
//! guessed) and reported via the optional [`ValuationMeta`] out-param.
//!
//! See [`PriceGraph`] for the edge set, edge ordering and tie-breaking rules,
//! all of which are held to hledger's behaviour.
//!
//! A [`PriceDb`] never copies a price: it is a stack of shared
//! [`PriceTable`]s (the journal's own, the cost-inferred prices, live quotes,
//! …), so building one per request costs only its small layers, however many
//! `P` lines the journal holds.

use super::mixed_amount::MixedAmount;
use crate::decimal::{Dec, DecError, MAX_PARSE_PLACES};
use crate::model::{Amount, AmountStyle, Commodity, CostKind, PriceDirective, Transaction};
use crate::price_table::{AliasRate, Pair, PriceTable, Row};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// One layer of a [`PriceDb`]: a [`PriceTable`], optionally cut off so only
/// prices dated strictly before a date take part.
#[derive(Debug, Clone)]
pub struct PriceLayer {
    table: PriceTable,
    /// Date ids below this are in the layer (`u32::MAX`: all of them).
    limit: u32,
}

impl PriceLayer {
    /// Every price of `table`.
    #[must_use]
    pub fn all(table: PriceTable) -> PriceLayer {
        PriceLayer {
            table,
            limit: u32::MAX,
        }
    }

    /// The prices of `table` dated strictly before `cutoff`.
    #[must_use]
    pub fn before(table: PriceTable, cutoff: &str) -> PriceLayer {
        let limit = table.dates_before(cutoff);
        PriceLayer { table, limit }
    }

    /// Date ids in effect at `as_of`: every row whose date id is below it.
    fn bound(&self, as_of: &str) -> u32 {
        self.table.dates_through(as_of).min(self.limit)
    }

    /// The latest row of `pair` whose date id is below `bound`.
    fn latest<'a>(&'a self, pair: &'a Pair, bound: u32) -> Option<&'a Row> {
        let rows = self.table.rows(pair);
        // "Value it as of today" needs no search: every row is in effect.
        if rows.last().is_some_and(|newest| newest.date < bound) {
            return rows.last();
        }
        let in_effect = rows.partition_point(|row| row.date < bound);
        in_effect.checked_sub(1).map(|last| &rows[last])
    }

    /// How many of `pair`'s rows are in the layer at all.
    fn count(&self, pair: &Pair) -> usize {
        let rows = self.table.rows(pair);
        if self.limit == u32::MAX {
            rows.len()
        } else {
            rows.partition_point(|row| row.date < self.limit)
        }
    }

    /// The pair `from → to`, if this table prices it.
    fn pair(&self, from: &Commodity, to: &Commodity) -> Option<&Pair> {
        let from = self.table.commodity_id(from)?;
        let to = self.table.commodity_id(to)?;
        let pairs = self.table.pairs_from(from);
        pairs
            .binary_search_by_key(&to, |pair| pair.to)
            .ok()
            .map(|index| &pairs[index])
    }

    /// The pairs from `from`, ascending by target.
    fn pairs_from(&self, from: &Commodity) -> &[Pair] {
        self.table
            .commodity_id(from)
            .map_or(&[], |id| self.table.pairs_from(id))
    }
}

/// The prices a report reads, as [`PriceLayer`]s: a journal's [`PriceTable`]
/// (shared as it is), a few owned directives (tests, live quotes), or a
/// [`PriceStack`]. Report entry points take `&(impl PriceSet + ?Sized)` so any
/// of them can be passed as it is.
pub trait PriceSet {
    /// The layers, lowest precedence first.
    fn price_layers(&self) -> Vec<PriceLayer>;
}

impl PriceSet for PriceTable {
    fn price_layers(&self) -> Vec<PriceLayer> {
        vec![PriceLayer::all(self.clone())]
    }
}

impl PriceSet for [PriceDirective] {
    fn price_layers(&self) -> Vec<PriceLayer> {
        vec![PriceLayer::all(PriceTable::from(self))]
    }
}

impl PriceSet for Vec<PriceDirective> {
    fn price_layers(&self) -> Vec<PriceLayer> {
        self.as_slice().price_layers()
    }
}

impl<const N: usize> PriceSet for [PriceDirective; N] {
    fn price_layers(&self) -> Vec<PriceLayer> {
        self.as_slice().price_layers()
    }
}

/// A stack of [`PriceLayer`]s that is cheap to clone and extend: what a
/// forecast reads as "the real prices before the cutoff", and then "those plus
/// the grown ones", without copying a single price.
#[derive(Debug, Clone, Default)]
pub struct PriceStack(Vec<PriceLayer>);

impl PriceStack {
    /// The stack of `layers`, lowest precedence first.
    #[must_use]
    pub fn new(layers: Vec<PriceLayer>) -> PriceStack {
        PriceStack(layers)
    }

    /// This stack with `directives` on top.
    #[must_use]
    pub fn with_directives(&self, directives: &[PriceDirective]) -> PriceStack {
        let mut layers = self.0.clone();
        layers.push(PriceLayer::all(PriceTable::from(directives)));
        PriceStack(layers)
    }

    /// A [`PriceDb`] over the stack.
    #[must_use]
    pub fn db(&self) -> PriceDb {
        PriceDb::layered(self.0.clone())
    }
}

impl PriceSet for PriceStack {
    fn price_layers(&self) -> Vec<PriceLayer> {
        self.0.clone()
    }
}

/// A market-price lookup over a stack of [`PriceLayer`]s. Where two layers
/// price the same pair on the same date, the LATER layer wins, and within a
/// layer the later declaration — exactly as the old "concatenate, then
/// stable-sort by date" list did, so callers stack the cost-inferred prices
/// first and the explicit `P` directives after them (hledger's precedence).
#[derive(Debug, Clone)]
pub struct PriceDb {
    layers: Arc<[PriceLayer]>,
    /// Every commodity something is priced IN, ranked most-frequent first with
    /// lexical ties — the candidate valuation targets. Empty when there are no
    /// directives.
    targets: Vec<Commodity>,
    /// Every layer's commodity alias rates, the last resort of a search.
    aliases: Arc<[AliasRate]>,
    /// The graphs [`PriceDb::graph_at`] has built, by date.
    graphs: GraphMemo,
}

/// [`PriceDb::graph_at`]'s memo: one [`PriceGraph`] per `as_of` asked for.
///
/// A report values many balances at the same date — `income_statement_flows`
/// one per transaction, a balance sheet one per account — and each shares the
/// graph's memoized edges and rates. The memo lives and dies with its
/// [`PriceDb`], so it is never shared across journals. A `Mutex` rather than a
/// `RefCell` keeps `PriceDb` `Sync`.
#[derive(Default)]
struct GraphMemo(Mutex<BTreeMap<String, Arc<PriceGraph>>>);

/// Dates [`GraphMemo`] keeps before it starts over — a 60-point series fits, and
/// a long-lived [`PriceDb`] asked about ever-new dates cannot grow without bound.
const GRAPH_MEMO_CAP: usize = 64;

impl Clone for GraphMemo {
    /// A clone starts with an empty memo; graphs are cheap to rebuild once.
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for GraphMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphMemo").finish_non_exhaustive()
    }
}

/// A price as a lookup returns it: what [`Amount`] it denotes, borrowed from
/// the table that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceQuote<'a> {
    /// The commodity the price is in.
    pub commodity: &'a Commodity,
    /// The price per unit.
    pub quantity: Dec,
    /// How the price amount is displayed.
    pub style: &'a AmountStyle,
}

impl PriceQuote<'_> {
    /// The quote as an owned [`Amount`].
    #[must_use]
    pub fn to_amount(&self) -> Amount {
        Amount {
            commodity: self.commodity.clone(),
            quantity: self.quantity,
            style: self.style.clone(),
            cost: None,
            lot: None,
            commodity_as_written: None,
        }
    }
}

/// A [`PriceQuote`] and the date of the price it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatedQuote<'a> {
    /// The price's own date.
    pub date: &'a str,
    /// The price.
    pub price: PriceQuote<'a>,
}

/// One row found by a lookup, with enough to rank it against rows from other
/// pairs and layers.
#[derive(Clone, Copy)]
struct Hit<'a> {
    layer: usize,
    table: &'a PriceTable,
    pair: &'a Pair,
    row: &'a Row,
}

impl<'a> Hit<'a> {
    fn date(&self) -> &'a str {
        self.table.view(self.pair, self.row).date()
    }

    /// The precedence key: latest date, then later layer, then later
    /// declaration.
    fn key(&self) -> (&'a str, usize, u32) {
        (self.date(), self.layer, self.row.seq)
    }

    fn target(&self) -> &'a Commodity {
        self.table.commodity(self.pair.to)
    }

    fn quote(&self) -> PriceQuote<'a> {
        let view = self.table.view(self.pair, self.row);
        PriceQuote {
            commodity: view.target(),
            quantity: view.quantity(),
            style: view.style(),
        }
    }

    /// The price as an owned [`UsedPrice`].
    fn used(&self) -> UsedPrice {
        UsedPrice {
            layer: self.layer,
            commodity: self.table.commodity(self.pair.from).clone(),
            target: self.target().clone(),
            date: self.date().to_string(),
            price: self.quote().quantity,
            reversed: false,
        }
    }
}

/// The newer of two hits.
fn newer<'a>(a: Option<Hit<'a>>, b: Hit<'a>) -> Hit<'a> {
    match a {
        Some(a) if a.key() > b.key() => a,
        _ => b,
    }
}

impl PriceDb {
    /// Build a [`PriceDb`] from directives (in journal/declaration order).
    #[must_use]
    pub fn build(directives: &[PriceDirective]) -> PriceDb {
        PriceDb::layered([PriceLayer::all(PriceTable::from(directives))])
    }

    /// A [`PriceDb`] over one table, sharing it.
    #[must_use]
    pub fn from_table(table: &PriceTable) -> PriceDb {
        PriceDb::layered([PriceLayer::all(table.clone())])
    }

    /// A [`PriceDb`] over a journal's table or a few directives.
    #[must_use]
    pub fn from_source(prices: &(impl PriceSet + ?Sized)) -> PriceDb {
        PriceDb::layered(prices.price_layers())
    }

    /// The cost-inferred `inferred` prices with the `explicit` ones stacked
    /// above them, so an explicit price wins a same-date tie (hledger's
    /// precedence).
    #[must_use]
    pub fn with_inferred(
        inferred: &[PriceDirective],
        explicit: &(impl PriceSet + ?Sized),
    ) -> PriceDb {
        PriceDb::layered(
            std::iter::once(PriceLayer::all(PriceTable::from(inferred)))
                .chain(explicit.price_layers()),
        )
    }

    /// A [`PriceDb`] over `layers`, later layers winning same-date ties.
    #[must_use]
    pub fn layered(layers: impl IntoIterator<Item = PriceLayer>) -> PriceDb {
        let layers: Arc<[PriceLayer]> = layers.into_iter().collect();
        // Candidate valuation targets, ranked by how often something is priced in
        // them. A `BTreeMap`'s keys are already lexical, so a STABLE sort by
        // descending count leaves ties in lexical order.
        let mut counts: BTreeMap<&Commodity, usize> = BTreeMap::new();
        for layer in layers.iter() {
            for pair in layer.table.pairs() {
                let count = layer.count(pair);
                if count > 0 {
                    *counts.entry(layer.table.commodity(pair.to)).or_insert(0) += count;
                }
            }
        }
        let mut targets: Vec<Commodity> = counts.keys().map(|target| (*target).clone()).collect();
        targets.sort_by_key(|target| std::cmp::Reverse(counts[target]));
        let mut aliases: Vec<AliasRate> = Vec::new();
        for layer in layers.iter() {
            for rate in layer.table.alias_rates() {
                if !aliases.contains(rate) {
                    aliases.push(rate.clone());
                }
            }
        }
        PriceDb {
            targets,
            layers,
            aliases: aliases.into(),
            graphs: GraphMemo::default(),
        }
    }

    /// The latest row of every pair from `commodity` in effect at `as_of`, per
    /// layer.
    fn hits<'a>(&'a self, commodity: &Commodity, as_of: &str) -> impl Iterator<Item = Hit<'a>> {
        self.layers
            .iter()
            .enumerate()
            .flat_map(move |(index, layer)| {
                let bound = layer.bound(as_of);
                layer.pairs_from(commodity).iter().filter_map(move |pair| {
                    layer.latest(pair, bound).map(|row| Hit {
                        layer: index,
                        table: &layer.table,
                        pair,
                        row,
                    })
                })
            })
    }

    /// Every commodity `commodity` is priced in by some directive, at any date,
    /// ascending. Empty when nothing prices it.
    pub fn price_targets(&self, commodity: &Commodity) -> impl Iterator<Item = &Commodity> {
        self.layers
            .iter()
            .flat_map(|layer| {
                layer
                    .pairs_from(commodity)
                    .iter()
                    .filter(|pair| layer.count(pair) > 0)
                    .map(|pair| layer.table.commodity(pair.to))
            })
            .collect::<BTreeSet<&Commodity>>()
            .into_iter()
    }

    /// For each of `commodities`, every OTHER commodity some chain of prices
    /// connects it to, at any date, read either way along a price (a
    /// `P EUR $1.10` lets EUR be valued in $ and $ in EUR, as hledger's
    /// reversed edges do). Ordered as [`PriceDb::base_candidates`] (most
    /// priced-in first), then lexically. A commodity nothing prices maps to
    /// an empty list.
    ///
    /// "At any date" is a superset of what a valuation at one date can reach:
    /// a date before the first price leaves the commodity unpriced there,
    /// which [`value_at`] reports rather than guesses.
    #[must_use]
    pub fn value_targets<'a>(
        &self,
        commodities: impl IntoIterator<Item = &'a Commodity>,
    ) -> BTreeMap<Commodity, Vec<Commodity>> {
        let edges = self.undirected_edges();
        let rank = |commodity: &Commodity| {
            self.targets
                .iter()
                .position(|target| target == commodity)
                .unwrap_or(usize::MAX)
        };
        commodities
            .into_iter()
            .map(|root| {
                let mut seen: BTreeSet<&Commodity> = BTreeSet::from([root]);
                let mut queue = vec![root];
                while let Some(node) = queue.pop() {
                    for next in edges.get(node).into_iter().flatten() {
                        if seen.insert(next) {
                            queue.push(next);
                        }
                    }
                }
                let mut reached: Vec<Commodity> = seen
                    .into_iter()
                    .filter(|commodity| *commodity != root)
                    .cloned()
                    .collect();
                reached.sort_by_key(|commodity| rank(commodity));
                (root.clone(), reached)
            })
            .collect()
    }

    /// Of `candidates`, each that [`PriceDb::value_targets`] lists for at
    /// least one commodity of `from` other than itself: the union of their
    /// lists, narrowed to `candidates`, in one walk of the price graph rather
    /// than one per commodity (a journal holding forty funds among thousands
    /// would walk the same thousands forty times).
    #[must_use]
    pub fn connected_targets(
        &self,
        from: &BTreeSet<Commodity>,
        candidates: &BTreeSet<Commodity>,
    ) -> BTreeSet<Commodity> {
        let edges = self.undirected_edges();
        // Label the connected part of the graph around each commodity of
        // `from`, counting how many of `from` each part holds.
        let mut part_of: BTreeMap<&Commodity, usize> = BTreeMap::new();
        let mut held_in: Vec<usize> = Vec::new();
        for root in from {
            if let Some(&part) = part_of.get(root) {
                held_in[part] += 1;
                continue;
            }
            let part = held_in.len();
            held_in.push(1);
            part_of.insert(root, part);
            let mut queue = vec![root];
            while let Some(node) = queue.pop() {
                for next in edges.get(node).into_iter().flatten() {
                    if !part_of.contains_key(next) {
                        part_of.insert(next, part);
                        queue.push(next);
                    }
                }
            }
        }
        candidates
            .iter()
            .filter(|candidate| {
                part_of
                    .get(candidate)
                    .is_some_and(|&part| held_in[part] > usize::from(from.contains(*candidate)))
            })
            .cloned()
            .collect()
    }

    /// Every pair some layer prices, as neighbours both ways.
    fn undirected_edges(&self) -> BTreeMap<&Commodity, BTreeSet<&Commodity>> {
        let mut edges: BTreeMap<&Commodity, BTreeSet<&Commodity>> = BTreeMap::new();
        for layer in self.layers.iter() {
            for pair in layer.table.pairs() {
                if layer.count(pair) == 0 {
                    continue;
                }
                let (from, to) = (
                    layer.table.commodity(pair.from),
                    layer.table.commodity(pair.to),
                );
                edges.entry(from).or_default().insert(to);
                edges.entry(to).or_default().insert(from);
            }
        }
        edges
    }

    /// Every commodity some price in the database prices, ascending.
    #[must_use]
    pub fn priced(&self) -> BTreeSet<Commodity> {
        self.layers
            .iter()
            .flat_map(|layer| {
                layer
                    .table
                    .pairs()
                    .iter()
                    .filter(|pair| layer.count(pair) > 0)
                    .map(|pair| layer.table.commodity(pair.from).clone())
            })
            .collect()
    }

    /// Whether any directive, at any date, prices `commodity` directly in
    /// `target`.
    #[must_use]
    pub fn ever_priced_in(&self, commodity: &Commodity, target: &Commodity) -> bool {
        self.layers.iter().any(|layer| {
            layer
                .pair(commodity, target)
                .is_some_and(|pair| layer.count(pair) > 0)
        })
    }

    /// The latest price of `commodity` IN EACH TARGET it is priced in, as of
    /// `as_of`, newest first (latest date, then the later-declared). Empty when
    /// nothing prices `commodity` by then.
    ///
    /// Walking this list and taking the first entry that satisfies a test on
    /// its TARGET is exactly what scanning every in-effect directive
    /// newest-first used to do — an older directive in the same target can
    /// never be the first match — at one binary search per pair instead of a
    /// walk of the commodity's whole history.
    #[must_use]
    pub fn in_effect_by_target(&self, commodity: &Commodity, as_of: &str) -> Vec<DatedQuote<'_>> {
        let mut best: BTreeMap<&Commodity, Hit<'_>> = BTreeMap::new();
        for hit in self.hits(commodity, as_of) {
            let slot = best.remove(hit.target());
            best.insert(hit.target(), newer(slot, hit));
        }
        let mut hits: Vec<Hit<'_>> = best.into_values().collect();
        hits.sort_by(|a, b| b.key().cmp(&a.key()));
        hits.iter()
            .map(|hit| DatedQuote {
                date: hit.date(),
                price: hit.quote(),
            })
            .collect()
    }

    /// Latest `P` directive for `commodity` dated ≤ `as_of`, regardless of the
    /// target it is priced in.
    #[must_use]
    pub fn lookup(&self, commodity: &Commodity, as_of: &str) -> Option<PriceQuote<'_>> {
        self.hits(commodity, as_of)
            .fold(None, |best, hit| Some(newer(best, hit)))
            .map(|hit| hit.quote())
    }

    /// Latest `P` directive dated ≤ `as_of` pricing `commodity` directly in
    /// `target`.
    #[must_use]
    pub fn lookup_in(
        &self,
        commodity: &Commodity,
        target: &Commodity,
        as_of: &str,
    ) -> Option<PriceQuote<'_>> {
        self.direct_hit(commodity, target, as_of)
            .map(|hit| hit.quote())
    }

    /// What one unit of `from` is worth in `to` at `as_of`, and the prices it
    /// took — [`value_at`]'s rate (a direct price when there is one, else the
    /// [`PriceGraph`]'s chain), with its provenance. `None` when nothing
    /// connects them, and for `from == to`, which needs no price.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while combining a chain.
    pub fn route(
        &self,
        from: &Commodity,
        to: &Commodity,
        as_of: &str,
    ) -> Result<Option<Route>, DecError> {
        if from == to {
            return Ok(None);
        }
        if let Some(hit) = self.direct_hit(from, to, as_of) {
            return Ok(Some(Route {
                rate: hit.quote().quantity,
                used: vec![hit.used()],
            }));
        }
        self.graph_at(as_of).route(from, to)
    }

    /// The latest price of `commodity` at `as_of`, in whatever it is priced
    /// in, reading only the layers at index `min_layer` and above: hledger's
    /// "default valuation commodity" for `-V`, with the lower layers (unit
    /// alias rates, which are no market price) left out.
    #[must_use]
    pub fn latest_from(
        &self,
        commodity: &Commodity,
        as_of: &str,
        min_layer: usize,
    ) -> Option<UsedPrice> {
        self.latest_from_where(commodity, as_of, min_layer, |_| true)
    }

    /// [`PriceDb::latest_from`], over the prices whose target `target_ok`
    /// accepts.
    #[must_use]
    pub fn latest_from_where(
        &self,
        commodity: &Commodity,
        as_of: &str,
        min_layer: usize,
        target_ok: impl Fn(&Commodity) -> bool,
    ) -> Option<UsedPrice> {
        self.hits(commodity, as_of)
            .filter(|hit| hit.layer >= min_layer && target_ok(hit.target()))
            .fold(None, |best, hit| Some(newer(best, hit)))
            .map(|hit| hit.used())
    }

    /// The latest price INTO `commodity` at `as_of` in the layer at index
    /// `layer` alone, from a commodity `from_ok` accepts, marked
    /// [`UsedPrice::reversed`]: what a price of something else says one unit
    /// of `commodity` is worth, read backwards. As stored, so its `commodity`
    /// is the other one and its `price` is per unit of that.
    #[must_use]
    pub fn latest_into(
        &self,
        commodity: &Commodity,
        as_of: &str,
        layer: usize,
        from_ok: impl Fn(&Commodity) -> bool,
    ) -> Option<UsedPrice> {
        let price_layer = self.layers.get(layer)?;
        let id = price_layer.table.commodity_id(commodity)?;
        let bound = price_layer.bound(as_of);
        price_layer
            .table
            .pairs_to(id)
            .filter(|pair| from_ok(price_layer.table.commodity(pair.from)))
            .filter_map(|pair| {
                price_layer.latest(pair, bound).map(|row| Hit {
                    layer,
                    table: &price_layer.table,
                    pair,
                    row,
                })
            })
            .fold(None, |best, hit| Some(newer(best, hit)))
            .map(|hit| UsedPrice {
                reversed: true,
                ..hit.used()
            })
    }

    /// Whether some price in a layer at index `min_layer` or above is dated on
    /// or before `as_of`.
    #[must_use]
    pub fn any_by(&self, as_of: &str, min_layer: usize) -> bool {
        self.layers
            .iter()
            .skip(min_layer)
            .any(|layer| layer.bound(as_of) > 0)
    }

    /// Every commodity something is priced IN, at any date, by a price in a
    /// layer at index `min_layer` or above.
    #[must_use]
    pub fn targets_from(&self, min_layer: usize) -> BTreeSet<Commodity> {
        self.layers
            .iter()
            .skip(min_layer)
            .flat_map(|layer| {
                layer
                    .table
                    .pairs()
                    .iter()
                    .filter(|pair| layer.count(pair) > 0)
                    .map(|pair| layer.table.commodity(pair.to).clone())
            })
            .collect()
    }

    /// [`PriceDb::lookup_in`]'s row, with its layer.
    fn direct_hit(
        &self,
        commodity: &Commodity,
        target: &Commodity,
        as_of: &str,
    ) -> Option<Hit<'_>> {
        self.layers
            .iter()
            .enumerate()
            .filter_map(|(index, layer)| {
                let pair = layer.pair(commodity, target)?;
                let row = layer.latest(pair, layer.bound(as_of))?;
                Some(Hit {
                    layer: index,
                    table: &layer.table,
                    pair,
                    row,
                })
            })
            .fold(None, |best, hit| Some(newer(best, hit)))
    }

    /// Default valuation target (most frequent price commodity; `None` when
    /// there are no directives).
    #[must_use]
    pub fn base_commodity(&self) -> Option<&Commodity> {
        self.targets.first()
    }

    /// Every commodity something is priced IN, most frequent first (lexical
    /// ties) — [`PriceDb::base_commodity`] is just the head of this list.
    ///
    /// Frequency alone is a poor way to pick ONE valuation commodity, because it
    /// has no idea what is being valued: three jotted-down `P … EUR` travel
    /// cross-rates outvote the single `P VTI $120.00` that prices an entire
    /// portfolio, and the portfolio then reads as zero because nothing connects
    /// VTI to EUR (HOLD-3). Callers that know what they need to value should walk
    /// these candidates and take the first one that actually prices it — see
    /// `holdings::engine::choose_base`. hledger sidesteps the question by valuing
    /// each commodity in ITS OWN latest price target rather than choosing a
    /// single base at all.
    #[must_use]
    pub fn base_candidates(&self) -> &[Commodity] {
        &self.targets
    }

    /// The market-price graph in effect at `as_of` — hledger's
    /// `makePriceGraph`. Memoized per date on this [`PriceDb`], so every
    /// valuation at that date shares its edges and rates.
    #[must_use]
    pub fn graph_at(&self, as_of: &str) -> Arc<PriceGraph> {
        let mut memo = self.graphs.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(graph) = memo.get(as_of) {
            return Arc::clone(graph);
        }
        if memo.len() >= GRAPH_MEMO_CAP {
            memo.clear();
        }
        let graph = Arc::new(PriceGraph {
            bounds: self.layers.iter().map(|layer| layer.bound(as_of)).collect(),
            layers: Arc::clone(&self.layers),
            aliases: Arc::clone(&self.aliases),
            state: Mutex::default(),
        });
        memo.insert(as_of.to_string(), Arc::clone(&graph));
        graph
    }
}

/// One fixed price per unit alias: `commodity TOK ; alias: 1e-3 kTOK` prices
/// `TOK` at `0.001 kTOK` from the earliest date, as hledger 2's `-X kTOK`
/// converts through the alias. None of these is a directive of the journal's.
pub(crate) fn unit_alias_directives(
    aliases: &[crate::model::CommodityAlias],
) -> Vec<PriceDirective> {
    let style = crate::view::wire::default_style();
    crate::parse::unit_alias_rates(aliases)
        .into_iter()
        .map(|(canonical, symbol, rate)| PriceDirective {
            date: "0000-01-01".to_string(),
            commodity: canonical,
            price: Amount {
                commodity: Commodity(symbol),
                quantity: rate,
                style: style.clone(),
                cost: None,
                lot: None,
                commodity_as_written: None,
            },
            source_file: std::path::PathBuf::new(),
        })
        .collect()
}

/// The prefix of `items` — sorted ascending by `date_of` — dated on or before
/// `as_of`: its last element is the latest one in effect. The newest item is
/// tested before any search, so "as of today" costs one compare.
pub fn on_or_before<'a, T>(items: &'a [T], as_of: &str, date_of: impl Fn(&T) -> &str) -> &'a [T] {
    if items.last().is_some_and(|newest| date_of(newest) <= as_of) {
        return items;
    }
    &items[..items.partition_point(|item| date_of(item) <= as_of)]
}

/// The market-price graph in effect on a single date — hledger's `PriceGraph`,
/// from [`PriceDb::graph_at`].
///
/// hledger's preference order, which [`PriceGraph::rate`] reproduces:
///
/// 1. the shortest chain of *forward* edges (a declared or inferred `P`), then
/// 2. the shortest chain that may also use *reverse* edges (`1/rate`, added only
///    for pairs that have no forward edge of their own).
///
/// At most one forward edge exists per directed pair: the pair's latest price
/// on or before the date. A one-hop chain is just a direct price, so this
/// subsumes the direct-only lookup; and because a forward chain of ANY length
/// is preferred over a reverse edge, `A→B→C` beats `1/(C→A)`.
///
/// Ties between equal-length chains resolve exactly as hledger's
/// `pricesShortestPath` does: edges are ordered by `(from, to)` ascending with
/// every reverse edge after every forward one (each in its originating forward
/// edge's position), the breadth-first frontier is extended in order, and the
/// left-most complete path at the first complete length wins. Verified against
/// hledger 1.52 — see `tests/reports_prices.rs`.
///
/// LAZY: a node's edges are found (one binary search per pair touching it) only
/// when a search reaches it, and kept for the graph's life. A journal pricing
/// thousands of funds it never held pays nothing for them unless a search has
/// to walk through them.
pub struct PriceGraph {
    layers: Arc<[PriceLayer]>,
    /// Per layer, the date-id bound in effect at the graph's date.
    bounds: Vec<u32>,
    /// Commodity alias rates, tried only when market prices can't convert.
    aliases: Arc<[AliasRate]>,
    state: Mutex<GraphState>,
}

impl std::fmt::Debug for PriceGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PriceGraph").finish_non_exhaustive()
    }
}

/// A node's outgoing edges, in hledger's edge order.
type Edges = Arc<[Edge]>;

/// One edge out of a node: one unit of it is worth `rate` units of `to`.
#[derive(Debug, Clone, Copy)]
struct Edge {
    to: usize,
    rate: Dec,
    kind: EdgeKind,
    /// For a rate read backwards, the price as written (one `to` unit in
    /// the node's units): `rate` is its reciprocal, rounded when it doesn't
    /// end.
    backwards: Option<Dec>,
}

/// Where an [`Edge`] came from, so a route can name the prices it used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    /// A price of the node itself, in `to`.
    Forward,
    /// A price of `to` in the node, read backwards (`1/rate`).
    Reverse,
    /// A commodity alias's fixed rate.
    Alias,
}

/// One hop of a chain [`PriceGraph::shortest_path`] found.
#[derive(Debug, Clone, Copy)]
struct Step {
    from: usize,
    to: usize,
    rate: Dec,
    kind: EdgeKind,
    /// As [`Edge::backwards`].
    backwards: Option<Dec>,
}

/// An amount converted along a chain of prices ([`PriceGraph::value`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Converted {
    /// The value.
    pub quantity: Dec,
    /// Whether it is exact; else it doesn't end and is rounded.
    pub exact: bool,
}

/// A price a valuation was made with: one unit of `commodity` was worth
/// `price` units of `target` from `date`, as the price layer at index
/// `layer` of its [`PriceDb`] said.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsedPrice {
    /// The [`PriceDb`] layer the price is in, lowest precedence first.
    pub layer: usize,
    /// The commodity priced.
    pub commodity: Commodity,
    /// The commodity it is priced in.
    pub target: Commodity,
    /// The price's own date.
    pub date: String,
    /// Units of `target` per unit of `commodity`.
    pub price: Dec,
    /// Whether the route read it backwards, from `target` to `commodity`.
    pub reversed: bool,
}

/// What one unit of a commodity is worth in another, and the prices that
/// rate was made from ([`PriceDb::route`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Units of the target per unit of the commodity.
    pub rate: Dec,
    /// Every market price on the way, in order. Alias rates are not prices
    /// and are not listed.
    pub used: Vec<UsedPrice>,
}

/// What a [`PriceGraph`] has found so far.
#[derive(Default)]
struct GraphState {
    /// Node ids of every commodity a search has met.
    ids: HashMap<Commodity, usize>,
    names: Vec<Commodity>,
    /// Per node: forward edges, then forward + reverse edges.
    forward: Vec<Option<Edges>>,
    all: Vec<Option<Edges>>,
    /// Every `(from, to)` rate answered, `None` included.
    rates: HashMap<(usize, usize), Option<Dec>>,
    /// Every `(from, to)` chain found, `None` included.
    chains: HashMap<(usize, usize), Option<Arc<[Step]>>>,
}

impl GraphState {
    fn id(&mut self, commodity: &Commodity) -> usize {
        if let Some(&id) = self.ids.get(commodity) {
            return id;
        }
        let id = self.names.len();
        self.ids.insert(commodity.clone(), id);
        self.names.push(commodity.clone());
        self.forward.push(None);
        self.all.push(None);
        id
    }
}

impl PriceGraph {
    /// What one unit of `from` is worth in `to`, or `None` when no chain of
    /// prices connects them (or when they are the same commodity, which hledger
    /// also reports as "no price" — the caller treats it as identity).
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while combining a chain.
    pub fn rate(&self, from: &Commodity, to: &Commodity) -> Result<Option<Dec>, DecError> {
        if from == to {
            return Ok(None);
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (start, end) = (state.id(from), state.id(to));
        if let Some(rate) = state.rates.get(&(start, end)) {
            return Ok(*rate);
        }
        let rate = self
            .chain(&mut state, start, end)
            .map(|chain| chain_rate(&rates(&chain)))
            .transpose()?;
        state.rates.insert((start, end), rate);
        Ok(rate)
    }

    /// What `quantity` units of `from` are worth in `to`, along the chain
    /// [`Self::rate`] takes, without rounding a price read backwards: the
    /// quantity times each price on the chain as written, divided once by
    /// those read backwards. hledger's reciprocal of a price is a 255-place
    /// `Decimal`, so `3000 $` at `P € $1.20` is `€2500` there, where
    /// `3000 × 0.8333333333` would not be. A division that doesn't end is
    /// rounded half-even at `max_places` and marked inexact. `None` as for
    /// [`Self::rate`].
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn value(
        &self,
        quantity: Dec,
        from: &Commodity,
        to: &Commodity,
        max_places: u32,
    ) -> Result<Option<Converted>, DecError> {
        if from == to {
            return Ok(None);
        }
        let chain = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let (start, end) = (state.id(from), state.id(to));
            self.chain(&mut state, start, end)
        };
        let Some(chain) = chain else {
            return Ok(None);
        };
        match converted(quantity, &chain, max_places) {
            // Too many places for one division: the rounded rate instead.
            Err(DecError::Overflow) => Ok(Some(Converted {
                quantity: quantity.mul(chain_rate(&rates(&chain))?)?,
                exact: chain.iter().all(|step| step.backwards.is_none()),
            })),
            other => other.map(Some),
        }
    }

    /// The chain from `start` to `end`, found once: hledger's search order,
    /// a forward chain, then any chain; then, as a last resort, both again
    /// with commodity aliases as fixed rates.
    fn chain(&self, state: &mut GraphState, start: usize, end: usize) -> Option<Arc<[Step]>> {
        if let Some(chain) = state.chains.get(&(start, end)) {
            return chain.clone();
        }
        let chain: Option<Arc<[Step]>> = self
            .shortest_path(state, start, end, false, false)
            .or_else(|| self.shortest_path(state, start, end, true, false))
            .or_else(|| {
                (!self.aliases.is_empty())
                    .then(|| {
                        self.shortest_path(state, start, end, false, true)
                            .or_else(|| self.shortest_path(state, start, end, true, true))
                    })
                    .flatten()
            })
            .map(Into::into);
        state.chains.insert((start, end), chain.clone());
        chain
    }

    /// [`PriceGraph::rate`], with the market prices the chain is made of.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow while combining a chain.
    pub fn route(&self, from: &Commodity, to: &Commodity) -> Result<Option<Route>, DecError> {
        if from == to {
            return Ok(None);
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (start, end) = (state.id(from), state.id(to));
        let Some(chain) = self.chain(&mut state, start, end) else {
            return Ok(None);
        };
        let rate = chain_rate(&rates(&chain))?;
        let used = chain
            .iter()
            .filter_map(|step| {
                let (priced, target, reversed) = match step.kind {
                    EdgeKind::Alias => return None,
                    EdgeKind::Forward => (step.from, step.to, false),
                    EdgeKind::Reverse => (step.to, step.from, true),
                };
                let (priced, target) = (state.names[priced].clone(), state.names[target].clone());
                self.forward_hits(&priced)
                    .get(&target)
                    .map(|hit| UsedPrice {
                        reversed,
                        ..hit.used()
                    })
            })
            .collect();
        Ok(Some(Route { rate, used }))
    }

    /// The forward edges out of `node`: each target's latest price across the
    /// layers, ascending by target.
    fn forward_hits<'a>(&'a self, node: &Commodity) -> BTreeMap<&'a Commodity, Hit<'a>> {
        let mut best: BTreeMap<&Commodity, Hit<'_>> = BTreeMap::new();
        for (index, layer) in self.layers.iter().enumerate() {
            for pair in layer.pairs_from(node) {
                if let Some(row) = layer.latest(pair, self.bounds[index]) {
                    let hit = Hit {
                        layer: index,
                        table: &layer.table,
                        pair,
                        row,
                    };
                    let slot = best.remove(hit.target());
                    best.insert(hit.target(), newer(slot, hit));
                }
            }
        }
        best
    }

    /// `node`'s outgoing edges, computed on first use. With `reverse`, the
    /// forward edges are followed by the reversed edges of pairs INTO `node`
    /// that have no forward edge back, ascending by the commodity they reach —
    /// their position in hledger's `forwardprices ++ reverseprices` list.
    fn edges(&self, state: &mut GraphState, node: usize, reverse: bool) -> Edges {
        let cached = if reverse {
            &state.all[node]
        } else {
            &state.forward[node]
        };
        if let Some(edges) = cached {
            return Arc::clone(edges);
        }
        let name = state.names[node].clone();
        let forward = self.forward_hits(&name);
        let mut edges: Vec<Edge> = forward
            .iter()
            .map(|(target, hit)| Edge {
                to: state.id(target),
                rate: hit.quote().quantity,
                kind: EdgeKind::Forward,
                backwards: None,
            })
            .collect();
        let forward_edges: Edges = edges.clone().into();
        if reverse {
            let mut back: BTreeMap<&Commodity, Hit<'_>> = BTreeMap::new();
            for (index, layer) in self.layers.iter().enumerate() {
                let Some(id) = layer.table.commodity_id(&name) else {
                    continue;
                };
                for pair in layer.table.pairs_to(id) {
                    let source = layer.table.commodity(pair.from);
                    if forward.contains_key(source) {
                        continue;
                    }
                    if let Some(row) = layer.latest(pair, self.bounds[index]) {
                        let hit = Hit {
                            layer: index,
                            table: &layer.table,
                            pair,
                            row,
                        };
                        let slot = back.remove(source);
                        back.insert(source, newer(slot, hit));
                    }
                }
            }
            for (source, hit) in back {
                let unit = hit.quote().quantity;
                if let Some(rate) = reverse_rate(unit) {
                    edges.push(Edge {
                        to: state.id(source),
                        rate,
                        kind: EdgeKind::Reverse,
                        backwards: Some(unit),
                    });
                }
            }
            let all: Edges = edges.into();
            state.forward[node] = Some(forward_edges);
            state.all[node] = Some(Arc::clone(&all));
            all
        } else {
            state.forward[node] = Some(Arc::clone(&forward_edges));
            forward_edges
        }
    }

    /// `node`'s edges (as [`PriceGraph::edges`]) followed by its commodity
    /// alias rates, each to a commodity it has no market price with, in
    /// declaration order: one `canonical` unit is `per_canonical` `alias`
    /// units, and the reverse.
    fn alias_edges(&self, state: &mut GraphState, node: usize, reverse: bool) -> Edges {
        let market = self.edges(state, node, true);
        let mut edges: Vec<Edge> = self.edges(state, node, reverse).to_vec();
        let name = state.names[node].clone();
        for alias in self.aliases.iter() {
            let (other, rate, backwards) = if alias.canonical == name {
                (&alias.alias, Some(alias.per_canonical), None)
            } else if alias.alias == name {
                (
                    &alias.canonical,
                    reverse_rate(alias.per_canonical),
                    Some(alias.per_canonical),
                )
            } else {
                continue;
            };
            let other = state.id(other);
            if let Some(rate) = rate
                && !market.iter().any(|edge| edge.to == other)
                && !edges.iter().any(|edge| edge.to == other)
            {
                edges.push(Edge {
                    to: other,
                    rate,
                    kind: EdgeKind::Alias,
                    backwards,
                });
            }
        }
        edges.into()
    }

    /// The forward-only chain from `from` to `to`, as its edge rates.
    #[cfg(test)]
    fn forward_chain(&self, from: &Commodity, to: &Commodity) -> Option<Vec<Dec>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (start, end) = (state.id(from), state.id(to));
        self.shortest_path(&mut state, start, end, false, false)
            .map(|chain| rates(&chain))
    }

    /// The hops of the shortest chain from `start` to `end`, or `None` when
    /// there is none — hledger's `pricesShortestPath`, in `O(V+E)` over the
    /// nodes it actually reaches.
    ///
    /// hledger enumerates every simple path breadth-first, extending each
    /// partial path by its end node's edges in edge-list order, and takes the
    /// left-most complete path of the first complete length. A plain
    /// breadth-first search that visits each node's edges in that same order
    /// and remembers, per node, only the edge that FIRST reached it picks the
    /// same chain.
    fn shortest_path(
        &self,
        state: &mut GraphState,
        start: usize,
        end: usize,
        reverse: bool,
        aliases: bool,
    ) -> Option<Vec<Step>> {
        let mut reached_by: HashMap<usize, Step> = HashMap::new();
        let mut seen: HashSet<usize> = HashSet::from([start]);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            let edges = if aliases {
                self.alias_edges(state, node, reverse)
            } else {
                self.edges(state, node, reverse)
            };
            for edge in edges.iter() {
                let next = edge.to;
                if !seen.insert(next) {
                    continue;
                }
                reached_by.insert(
                    next,
                    Step {
                        from: node,
                        to: next,
                        rate: edge.rate,
                        kind: edge.kind,
                        backwards: edge.backwards,
                    },
                );
                if next == end {
                    let mut chain = Vec::new();
                    let mut at = end;
                    while let Some(&step) = reached_by.get(&at) {
                        chain.push(step);
                        if step.from == start {
                            break;
                        }
                        at = step.from;
                    }
                    chain.reverse();
                    return Some(chain);
                }
                queue.push_back(next);
            }
        }
        None
    }
}

/// Maximum fractional places kept for a rate we DERIVE (a reversed edge or a
/// multi-hop chain).
///
/// hledger's rates are `Data.Decimal`s, so its `1/rate` saturates at that type's
/// 255-place ceiling — effectively exact — and is merely *displayed* at
/// `defaultMaxPrecision` (8). `Dec` is `i128`-backed, so neither an unbounded
/// reciprocal nor an unbounded chain product is representable. We keep
/// [`MAX_PARSE_PLACES`] places, the most a price can carry once parsed, which is
/// finer than anything hledger prints, and round half-even beyond that.
const MAX_RATE_PLACES: u32 = MAX_PARSE_PLACES;

/// Combine a chain's edge rates into one rate, as hledger does: the exact
/// product (its `Decimal` multiply normalizes, stripping trailing zeros) padded
/// back out to the widest scale seen among the edges (`setMinDecimalPlaces`).
///
/// ROUNDING HAPPENS HERE, once per hop, and only above
/// `max(MAX_RATE_PLACES, widest edge scale)`. A single-edge chain therefore
/// returns that edge's rate bit-for-bit (normalizing then padding back to its own
/// scale is the identity), so direct valuation is unchanged; only chains, whose
/// scales would otherwise add up and overflow `i128`, are capped.
fn chain_rate(rates: &[Dec]) -> Result<Dec, DecError> {
    let min_places = rates.iter().map(|rate| rate.places).max().unwrap_or(0);
    let max_places = min_places.max(MAX_RATE_PLACES);
    let product = rates.iter().try_fold(Dec::new(1, 0), |acc, rate| {
        capped(acc.mul(*rate)?, max_places)
    })?;
    padded(product, min_places)
}

/// The rates of `chain`'s hops, in order.
fn rates(chain: &[Step]) -> Vec<Dec> {
    chain.iter().map(|step| step.rate).collect()
}

/// `quantity` converted along `chain` (see [`PriceGraph::value`]).
fn converted(quantity: Dec, chain: &[Step], max_places: u32) -> Result<Converted, DecError> {
    let mut numerator = quantity;
    let mut denominator: Option<Dec> = None;
    for step in chain {
        match step.backwards {
            // hledger reverses a zero price to zero.
            Some(unit) if unit.mantissa == 0 => {
                return Ok(Converted {
                    quantity: Dec::zero(),
                    exact: true,
                });
            }
            Some(unit) => {
                denominator = Some(match denominator {
                    Some(product) => product.mul(unit)?,
                    None => unit,
                });
            }
            None => numerator = numerator.mul(step.rate)?,
        }
    }
    let Some(denominator) = denominator else {
        return Ok(Converted {
            quantity: numerator,
            exact: true,
        });
    };
    let (quantity, exact) = numerator.div(denominator, max_places)?;
    Ok(Converted { quantity, exact })
}

/// Round `value` half-even down to at most `max_places` fractional places.
fn capped(value: Dec, max_places: u32) -> Result<Dec, DecError> {
    if value.places <= max_places {
        return Ok(value);
    }
    let divisor = pow10(value.places - max_places)?;
    Ok(Dec::new(
        div_round_half_even(value.mantissa, divisor)?,
        max_places,
    ))
}

/// Pad `value` with trailing zeros up to `min_places` fractional places.
fn padded(value: Dec, min_places: u32) -> Result<Dec, DecError> {
    if value.places >= min_places {
        return Ok(value);
    }
    let factor = pow10(min_places - value.places)?;
    Ok(Dec::new(
        value
            .mantissa
            .checked_mul(factor)
            .ok_or(DecError::Overflow)?,
        min_places,
    ))
}

/// The rate of a reversed edge: `1/unit`, exact when that terminates within
/// [`MAX_RATE_PLACES`] places and rounded half-even to that many otherwise.
///
/// This is what makes a commodity priced only as a cost/price DENOMINATOR
/// valuable at all. [`exact_reciprocal`] alone is not enough: `1/220` has a
/// prime factor of 11 and never terminates, so `10 AAPL @ $220.00` used to
/// leave the `-$2,200.00` cash leg unvalued. hledger reverses a zero rate to
/// zero rather than dropping the edge; we match that.
pub(crate) fn reverse_rate(unit: Dec) -> Option<Dec> {
    if unit.mantissa == 0 {
        return Some(Dec::zero());
    }
    if let Some(exact) = exact_reciprocal(unit)
        && exact.places <= MAX_RATE_PLACES
    {
        return Some(exact);
    }
    // 1/unit = 10^unit.places / |unit.mantissa|, scaled by 10^MAX_RATE_PLACES so
    // the single half-even division lands on that many fractional places.
    let sign = unit.mantissa.signum();
    let magnitude = unit.mantissa.checked_abs()?;
    let numerator = pow10(unit.places.checked_add(MAX_RATE_PLACES)?).ok()?;
    let quotient = div_round_half_even(numerator, magnitude).ok()?;
    Some(Dec::new(sign.checked_mul(quotient)?, MAX_RATE_PLACES))
}

/// Out-param for [`value_at`]: commodities that had to be skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValuationMeta {
    /// Commodities from which no chain of prices reaches the target at `as_of`,
    /// ascending and deduped — the invariant [`ValuationMeta::note_unpriced`]
    /// maintains, and the order every caller here already sorted into anyway.
    pub unpriced: Vec<Commodity>,
}

impl ValuationMeta {
    /// Record `commodity` as unreachable from the valuation target, keeping
    /// `unpriced` sorted and deduped.
    ///
    /// Sorted, so the "have I already recorded this?" test is a binary search.
    /// It used to be `Vec::contains` — a linear walk of `String` comparisons —
    /// run once per commodity inside a per-commodity loop, so a sink shared
    /// across a whole balance sheet cost `O(C²)` per valuation in the commodity
    /// count. That is invisible at five commodities and quadratic at two
    /// hundred.
    pub fn note_unpriced(&mut self, commodity: &Commodity) {
        if let Err(slot) = self.unpriced.binary_search(commodity) {
            self.unpriced.insert(slot, commodity.clone());
        }
    }
}

/// Non-normalizing exact multiply, mirroring `money.ts`'s `mul` (`m·m`, `p+p`,
/// NO trailing-zero stripping). The engine's canonical `Dec::mul` normalizes to
/// match hledger's parser; valuation must keep the TS representation so ported
/// expectations line up bit-for-bit.
///
/// `pub(crate)` so the holdings engine (`crate::holdings`) reuses the exact same
/// non-normalizing multiply for its basis/market-value math instead of
/// duplicating it.
pub(crate) fn mul_raw(a: Dec, b: Dec) -> Result<Dec, DecError> {
    let mantissa = a
        .mantissa
        .checked_mul(b.mantissa)
        .ok_or(DecError::Overflow)?;
    let places = a.places.checked_add(b.places).ok_or(DecError::Overflow)?;
    Ok(Dec::new(mantissa, places))
}

/// The places a price, or a value worked out from one, keeps: enough for a
/// coin's eighteen decimals, with room left to sum a whole portfolio of them.
const MAX_CONVERTED_PLACES: u32 = 20;

/// [`mul_raw`] for a price or an exchange rate, kept to
/// [`MAX_CONVERTED_PLACES`] (half-even; exact when it needs no more).
///
/// Exact products pile up places: a rate inferred from `@@` has sixteen, the
/// price it converts ten and a coin's quantity eight, and 34 places of even a
/// modest sum are more than an `i128` holds. When the exact product itself
/// doesn't fit, the operand with more places gives up its last ones until it
/// does, which leaves each some eighteen significant digits.
pub(crate) fn mul_converting(a: Dec, b: Dec) -> Result<Dec, DecError> {
    let (mut a, mut b) = (a, b);
    let product = loop {
        match mul_raw(a, b) {
            Ok(product) => break product,
            Err(overflow) => {
                let wider = if a.places >= b.places { &mut a } else { &mut b };
                let places = wider.places.checked_sub(1).ok_or(overflow)?;
                *wider = capped(*wider, places)?;
            }
        }
    };
    if product.places <= MAX_CONVERTED_PLACES {
        return Ok(product);
    }
    capped(product.normalized(), MAX_CONVERTED_PLACES)
}

/// `10^exp` as an `i128`, checked for overflow (mirrors `decimal::pow10`, which
/// is private to that module).
pub(crate) fn pow10(exp: u32) -> Result<i128, DecError> {
    10i128.checked_pow(exp).ok_or(DecError::Overflow)
}

/// Rounded division, half-even (banker's rounding) — port of the TS
/// `divRoundHalfEven`. `domain/money` has no `Dec` division on purpose; this is
/// the one place price/holdings math needs it.
///
/// The denominator is always positive at every call site (a share count or a
/// `|qty|`); a zero denominator is unreachable and is surfaced as the same
/// never-unwrapped overflow arm rather than panicking.
pub(crate) fn div_round_half_even(numerator: i128, denominator: i128) -> Result<i128, DecError> {
    if denominator == 0 {
        return Err(DecError::Overflow);
    }
    let negative = (numerator < 0) != (denominator < 0);
    let n = numerator.checked_abs().ok_or(DecError::Overflow)?;
    let d = denominator.checked_abs().ok_or(DecError::Overflow)?;
    let mut q = n / d;
    let r = n % d;
    let twice = r.checked_mul(2).ok_or(DecError::Overflow)?;
    if twice > d || (twice == d && q % 2 == 1) {
        q = q.checked_add(1).ok_or(DecError::Overflow)?;
    }
    Ok(if negative { -q } else { q })
}

/// Per-unit price from a `@@` total: `total / |qty|`, as the holdings engine
/// reads one. Cost inference ([`infer_market_prices`]) divides with
/// [`unit_price`].
///
/// hledger divides `Data.Decimal`s, so its unit price is effectively exact and
/// `unit × qty` gives back the total. `Dec` is `i128`-backed, so, as for the
/// rates we derive ([`MAX_RATE_PLACES`]), the quotient is kept to
/// [`MAX_RATE_PLACES`] places (or `total.p + qty.p`, when that is more) and
/// rounded half-even beyond. Trailing zeros are then dropped down to
/// `total.p + qty.p`, so a total that divides evenly reads as it always has:
/// `$2,000.00 @@ €1,700.00` is `€0.85`, while `$1,850.00 @@ €1,700.00` is
/// `€0.9189189189`, not `€0.92`.
pub(crate) fn per_unit_from_total(total: Dec, qty: Dec) -> Result<Dec, DecError> {
    let floor = total
        .places
        .checked_add(qty.places)
        .ok_or(DecError::Overflow)?;
    let places = floor.max(MAX_RATE_PLACES);
    // total / |qty| = (total.m / 10^total.p) / (|qty.m| / 10^qty.p), so the
    // quotient's mantissa at `places` is total.m · 10^(places − total.p + qty.p)
    // / |qty.m|.
    let exponent = places
        .checked_add(qty.places)
        .and_then(|sum| sum.checked_sub(total.places))
        .ok_or(DecError::Overflow)?;
    let scaled_total = total
        .mantissa
        .checked_mul(pow10(exponent)?)
        .ok_or(DecError::Overflow)?;
    let abs_qty = qty.mantissa.checked_abs().ok_or(DecError::Overflow)?;
    let mut mantissa = div_round_half_even(scaled_total, abs_qty)?;
    let mut kept = places;
    while kept > floor && mantissa % 10 == 0 {
        mantissa /= 10;
        kept -= 1;
    }
    Ok(Dec::new(mantissa, kept))
}

/// The exact multiplicative reciprocal of `unit` as a terminating `Dec`, or
/// `None` when `1/unit` does not terminate in base 10 (its reduced denominator
/// has a prime factor other than 2 or 5) or when `unit` is zero.
///
/// The exact arm of [`reverse_rate`], and what [`infer_market_prices`] uses to
/// emit a reverse `P` directive alongside a cost-inferred one, so a commodity
/// that appears only as a cost DENOMINATOR (e.g. the GLD gift's
/// `… @ 0.005 GLD` leg) is priced in the directive list itself and not only in
/// the valuation graph.
fn exact_reciprocal(unit: Dec) -> Option<Dec> {
    if unit.mantissa == 0 {
        return None;
    }
    let sign = unit.mantissa.signum();
    let magnitude = unit.mantissa.checked_abs()?;
    // 1/unit = 10^p / |m|; grow the decimal places `k` (from 0) until |m| divides
    // 10^(p+k) — i.e. the reciprocal terminates. `checked_pow` returning `None`
    // (10^exp overflowing i128) means it never will → non-terminating.
    let mut exp = unit.places;
    loop {
        let numerator = 10i128.checked_pow(exp)?;
        if numerator % magnitude == 0 {
            return Some(Dec::new(sign * (numerator / magnitude), exp - unit.places));
        }
        exp = exp.checked_add(1)?;
    }
}

/// Market-price directives INFERRED from `@`/`@@` cost annotations, mirroring
/// hledger's `--infer-market-prices`. For each posting amount carrying a cost,
/// infer `P <txn.date> <amount.commodity> <unit cost>` (a `@@` total is divided
/// by `|qty|` to a per-unit price). When the unit cost's reciprocal terminates,
/// the reverse directive `P <txn.date> <cost.commodity> <1/unit cost>` is
/// inferred too — matching hledger's valuation-time price-graph reversal, so a
/// commodity seen only as a cost DENOMINATOR (the GLD gift's
/// `equity … @ 0.005 GLD`) is still valued.
///
/// What counts, as hledger main values with `--infer-market-prices`
/// (checked on 2.0.99): a written `@`/`@@`, and a cost inferred for an entry
/// balanced by two commodities. Not a lot basis on its own (`2 BTC {$100}`
/// with no `@`, or the basis a transfer carries), and not the cost lot
/// tracking gives a disposal paid in kind (`_atcost-disposal`), which is its
/// basis again. A zero amount at a unit cost (`0 BTC @ $150`, the usual way
/// to record a price in an entry) counts; at a total cost it can't.
///
/// The result is in journal order (date asc, then txn index). Callers append the
/// explicit `P` directives AFTER these so an explicit price wins a same-date tie
/// (hledger's precedence).
///
/// # Errors
/// Returns [`DecError`] on decimal overflow (never for realistic journals).
pub fn infer_market_prices(txns: &[Transaction]) -> Result<Vec<PriceDirective>, DecError> {
    let mut ordered: Vec<&Transaction> = txns.iter().collect();
    ordered.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.index.0.cmp(&b.index.0)));

    let mut inferred: Vec<PriceDirective> = Vec::new();
    for txn in ordered {
        infer_from_txn(txn, &mut |price| inferred.push(price.to_directive()))?;
    }
    Ok(inferred)
}

/// [`infer_market_prices`] without the reverse directives: exactly the prices
/// hledger's `--infer-market-prices` adds, one per posting amount that carries
/// a cost, priced in the cost's commodity. A commodity seen only as a cost
/// DENOMINATOR is still reached, through the [`PriceGraph`]'s reversed edges,
/// as in hledger — but it is never a price target of its own, so a `$` paid
/// for tokens does not make tokens something `$` is "priced in".
///
/// # Errors
/// Returns [`DecError`] on decimal overflow (never for realistic journals).
pub fn infer_cost_prices(txns: &[Transaction]) -> Result<Vec<PriceDirective>, DecError> {
    let mut ordered: Vec<&Transaction> = txns.iter().collect();
    ordered.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.index.0.cmp(&b.index.0)));
    let mut inferred: Vec<PriceDirective> = Vec::new();
    for txn in ordered {
        infer_from_txn(txn, &mut |price| {
            if !price.reverse {
                inferred.push(price.to_directive());
            }
        })?;
    }
    Ok(inferred)
}

/// One directive [`infer_market_prices`] would infer, as BORROWED pieces.
///
/// Handing these out instead of a built [`PriceDirective`] lets a caller that
/// only counts or filters skip allocating a `String` per inference —
/// [`Inferred::to_directive`] is the only place that pays. That is also why
/// `source_file` is a `&Path` here.
struct Inferred<'a> {
    date: &'a str,
    /// The commodity being priced.
    commodity: &'a Commodity,
    /// The amount whose COMMODITY and STYLE the inferred price takes.
    priced_in: &'a Amount,
    /// The per-unit rate.
    quantity: Dec,
    /// The transaction's own file — see [`PriceDirective::source_file`], which
    /// documents why an inferred directive belongs to the file that implied it.
    source_file: &'a Path,
    /// The cost commodity priced in the posting's, `1/unit cost`, rather than
    /// the posting's commodity priced in the cost's.
    reverse: bool,
}

impl Inferred<'_> {
    fn to_directive(&self) -> PriceDirective {
        PriceDirective {
            date: self.date.to_string(),
            commodity: self.commodity.clone(),
            price: Amount {
                commodity_as_written: None,
                commodity: self.priced_in.commodity.clone(),
                quantity: self.quantity,
                style: self.priced_in.style.clone(),
                cost: None,
                lot: None,
            },
            source_file: self.source_file.to_path_buf(),
        }
    }
}

/// The places a price inferred from a `@@` total keeps when the division
/// doesn't end: enough that the total comes back to the cent and beyond
/// when multiplied out again.
const INFERRED_PRICE_PLACES: u32 = 16;

/// A `@@` total over `qty` units as a unit price: exact when the division
/// ends (`100 EUR @@ $110` is $1.1, as hledger infers it), else rounded half
/// to even at [`INFERRED_PRICE_PLACES`].
fn unit_price(total: Dec, qty: Dec) -> Result<Dec, DecError> {
    total
        .div(qty.abs()?, INFERRED_PRICE_PLACES)
        .map(|(unit, _)| unit)
}

/// Drive `emit` once per directive [`infer_market_prices`] would infer from
/// `txn`, in posting order, forward before reverse.
///
/// The single definition of WHAT is inferred, so the two callers — the one that
/// materializes directives and the one that only counts their targets — can
/// never drift apart on it.
///
/// # Errors
/// Returns [`DecError`] on decimal overflow while converting a `@@` total.
fn infer_from_txn<'a>(
    txn: &'a Transaction,
    emit: &mut impl FnMut(Inferred<'a>),
) -> Result<(), DecError> {
    // What counts is in `infer_market_prices`' docs.
    for posting in txn.postings.iter().filter(|p| !p.lot_marks.atcost_disposal) {
        for amount in &posting.amounts {
            let Some(cost) = amount.cost.as_deref() else {
                continue;
            };
            let unit = match cost.kind {
                CostKind::Unit => cost.amount.quantity,
                CostKind::Total if amount.quantity.is_zero() => continue,
                CostKind::Total => unit_price(cost.amount.quantity, amount.quantity)?,
            };
            // Forward: the posting's commodity priced in the cost commodity.
            emit(Inferred {
                date: &txn.date,
                commodity: &amount.commodity,
                priced_in: &cost.amount,
                quantity: unit,
                source_file: &txn.source_file,
                reverse: false,
            });
            // Reverse (only when 1/unit terminates): lets a commodity that
            // appears solely as a cost denominator still be valued.
            if let Some(reciprocal) = exact_reciprocal(unit) {
                emit(Inferred {
                    date: &txn.date,
                    commodity: &cost.amount.commodity,
                    priced_in: amount,
                    quantity: reciprocal,
                    source_file: &txn.source_file,
                    reverse: true,
                });
            }
        }
    }
    Ok(())
}

/// Value a [`MixedAmount`] in `target` at `as_of`: identity for `target` itself,
/// exact `mul_raw` by the [`PriceGraph`] rate otherwise. Commodities the target
/// is unreachable from are SKIPPED and, when `meta` is given, recorded there
/// (deduped).
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub fn value_at(
    ma: &MixedAmount,
    target: &Commodity,
    db: &PriceDb,
    as_of: &str,
    mut meta: Option<&mut ValuationMeta>,
) -> Result<Dec, DecError> {
    // The graph is fetched lazily, and only for commodities that actually need
    // a CHAIN. A direct price is a one-hop chain and one hop always wins, so
    // `PriceGraph::rate` would return exactly that price back (see
    // `a_direct_price_is_returned_unchanged`) — while the graph costs a pass
    // over every directive the first time a date asks for it, and a lock on
    // [`PriceDb`]'s memo after that. Keeping the direct hit on the old cheap
    // path leaves the common "everything is priced in the target" journal as
    // fast as it was: 5k `P` directives over 200 accounts × 12 buckets stays
    // ~6ms instead of ~215ms.
    let mut graph: Option<Arc<PriceGraph>> = None;
    let mut total = Dec::zero();
    for (commodity, qty) in ma.iter() {
        if commodity == target {
            total = total.add(*qty)?;
            continue;
        }
        let rate = match db.lookup_in(commodity, target, as_of) {
            Some(price) => Some(price.quantity),
            None => graph
                .get_or_insert_with(|| db.graph_at(as_of))
                .rate(commodity, target)?,
        };
        match rate {
            Some(rate) => {
                total = total.add(mul_raw(*qty, rate)?)?;
            }
            None => {
                if let Some(sink) = meta.as_deref_mut() {
                    sink.note_unpriced(commodity);
                }
            }
        }
    }
    Ok(total)
}

/// How many of `held` a valuation into `target` at `as_of` actually converts —
/// the numerator of the reports' `valueIn` admission test
/// ([`super::conversion::CommodityTally::admits`]). One unit of each commodity is
/// pushed through [`value_at`] itself — the same routes, at the same date — so
/// the count can never disagree with the valuation it admits.
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub(super) fn priced_count(
    held: &BTreeSet<Commodity>,
    target: &Commodity,
    db: &PriceDb,
    as_of: &str,
) -> Result<usize, DecError> {
    let units = held
        .iter()
        .try_fold(MixedAmount::new(), |mut units, commodity| {
            units.accumulate(commodity, Dec::new(1, 0))?;
            Ok::<_, DecError>(units)
        })?;
    let mut meta = ValuationMeta::default();
    value_at(&units, target, db, as_of, Some(&mut meta))?;
    Ok(held.len() - meta.unpriced.len())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{amount, price, txn, usd};
    use super::*;
    use crate::model::Cost;

    /// An amount carrying a per-unit (`@`) cost, for cost-inference tests.
    fn unit_cost(
        commodity: &str,
        mantissa: i128,
        places: u32,
        cost_commodity: &str,
        cost_mantissa: i128,
        cost_places: u32,
    ) -> Amount {
        let mut a = amount(commodity, mantissa, places);
        a.cost = Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: amount(cost_commodity, cost_mantissa, cost_places),
            inferred: false,
        }));
        a
    }

    fn directives() -> Vec<PriceDirective> {
        vec![
            price("2024-09-30", "EUR", amount("$", 111, 2)),
            price("2024-09-30", "AAPL", amount("$", 22800, 2)),
            price("2025-12-31", "EUR", amount("$", 110, 2)),
            price("2025-12-31", "AAPL", amount("$", 25500, 2)),
            price("2026-06-30", "EUR", amount("$", 116, 2)),
            // later same-commodity directive in a different target
            price("2026-06-30", "EUR", amount("GBP", 85, 2)),
        ]
    }

    fn c(s: &str) -> Commodity {
        Commodity(s.into())
    }

    #[test]
    fn a_converting_product_is_exact_until_it_has_too_many_places() {
        let product = |a, b| mul_converting(a, b).expect("fits");
        assert_eq!(
            product(Dec::new(150, 2), Dec::new(20, 1)),
            Dec::new(3000, 3)
        );
        // 1.00000000005 × 1.0000000005 needs 21 places.
        assert_eq!(
            product(Dec::new(100_000_000_005, 11), Dec::new(10_000_000_005, 10)),
            Dec::new(100_000_000_055_000_000_002, 20)
        );
        // 80,539.55 at 26 places times 1.23456789: past an `i128` when exact.
        let price = Dec::new(8_053_955 * 10i128.pow(24), 26);
        let value = product(price, Dec::new(123_456_789, 8));
        assert_eq!(value.rounded_even(4), Dec::new(994_315_423, 4));
        assert!(mul_converting(Dec::new(i128::MAX, 0), Dec::new(2, 0)).is_err());
    }

    #[test]
    fn lookup_returns_latest_le_asof_inclusive() {
        let db = PriceDb::build(&directives());
        assert_eq!(
            db.lookup(&c("AAPL"), "2025-12-30").unwrap().quantity,
            Dec::new(22800, 2)
        );
        assert_eq!(
            db.lookup(&c("AAPL"), "2025-12-31").unwrap().quantity,
            Dec::new(25500, 2)
        );
        assert_eq!(
            db.lookup(&c("AAPL"), "2026-07-08").unwrap().quantity,
            Dec::new(25500, 2)
        );
    }

    #[test]
    fn lookup_returns_none_before_first_or_unknown() {
        let db = PriceDb::build(&directives());
        assert!(db.lookup(&c("AAPL"), "2024-09-29").is_none());
        assert!(db.lookup(&c("DOGE"), "2026-07-08").is_none());
    }

    #[test]
    fn lookup_same_date_last_declared_wins() {
        let db = PriceDb::build(&directives());
        assert_eq!(
            db.lookup(&c("EUR"), "2026-06-30")
                .unwrap()
                .commodity
                .clone(),
            c("GBP")
        );
    }

    /// [`PriceDb::latest`] binary-searches for the in-effect prefix instead of
    /// filtering on the date while scanning backwards (PERF-5d). Pin it against
    /// the definition it replaced, at EVERY date in and around a series with
    /// duplicate dates and gaps — the boundaries are where an off-by-one would
    /// hide.
    #[test]
    fn latest_agrees_with_a_reverse_scan_at_every_date() {
        let series: Vec<PriceDirective> = [
            ("2024-01-10", 100),
            ("2024-03-05", 200),
            ("2024-03-05", 300), // same date twice: the LAST one wins
            ("2024-07-01", 400),
            ("2025-01-01", 500),
        ]
        .iter()
        .map(|(date, mantissa)| price(date, "AAPL", amount("$", *mantissa, 2)))
        .collect();
        let db = PriceDb::build(&series);

        for as_of in [
            "2023-12-31",
            "2024-01-09",
            "2024-01-10",
            "2024-01-11",
            "2024-03-04",
            "2024-03-05",
            "2024-03-06",
            "2024-06-30",
            "2024-07-01",
            "2024-12-31",
            "2025-01-01",
            "2025-01-02",
            "2099-01-01",
        ] {
            let want = series
                .iter()
                .rev()
                .find(|directive| directive.date.as_str() <= as_of)
                .map(|directive| directive.price.quantity);
            assert_eq!(
                db.lookup(&c("AAPL"), as_of).map(|price| price.quantity),
                want,
                "as_of {as_of}"
            );
        }
    }

    /// [`PriceDb::directives_in_effect`] is what lets a caller that needs a
    /// directive's DATE binary-search instead of scanning the raw slice
    /// (holdings' `latest_directive_price`), so it must be EXACTLY the `≤ as_of`
    /// prefix — in the same order — at every boundary, including the duplicated
    /// date where an off-by-one would hide.
    #[test]
    fn directives_in_effect_is_exactly_the_prefix_at_every_boundary() {
        let series: Vec<PriceDirective> = [
            ("2024-01-10", 100),
            ("2024-03-05", 200),
            ("2024-03-05", 300),
            ("2024-07-01", 400),
        ]
        .iter()
        .map(|(date, mantissa)| price(date, "AAPL", amount("$", *mantissa, 2)))
        .collect();
        let db = PriceDb::build(&series);
        for as_of in [
            "2023-12-31",
            "2024-01-10",
            "2024-03-04",
            "2024-03-05",
            "2024-06-30",
            "2024-07-01",
            "2099-01-01",
        ] {
            // One target, so the newest in-effect directive is the only entry,
            // and the LAST-declared of a same-date run.
            let want = series
                .iter()
                .rfind(|directive| directive.date.as_str() <= as_of)
                .map(|directive| (directive.date.clone(), directive.price.quantity));
            let got: Vec<(String, Dec)> = db
                .in_effect_by_target(&c("AAPL"), as_of)
                .iter()
                .map(|quote| (quote.date.to_string(), quote.price.quantity))
                .collect();
            assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "as_of {as_of}");
        }
        assert!(db.in_effect_by_target(&c("DOGE"), "2099-01-01").is_empty());
    }

    /// The membership test behind `meta.unpriced` is a binary search, so the
    /// list has to STAY sorted and deduped however the commodities arrive.
    #[test]
    fn note_unpriced_keeps_the_list_sorted_and_deduped() {
        let mut meta = ValuationMeta::default();
        for symbol in ["EUR", "AAPL", "EUR", "ZZZ", "AAPL", "$"] {
            meta.note_unpriced(&c(symbol));
        }
        assert_eq!(meta.unpriced, vec![c("$"), c("AAPL"), c("EUR"), c("ZZZ")]);
    }

    /// `graph_at` builds a date's graph once and hands every later caller the
    /// same one; another date gets its own, and the memo stays bounded.
    #[test]
    fn graph_at_is_memoized_per_date() {
        let db = PriceDb::build(&directives());
        let first = db.graph_at("2026-01-15");
        assert!(Arc::ptr_eq(&first, &db.graph_at("2026-01-15")));
        assert!(!Arc::ptr_eq(&first, &db.graph_at("2026-07-08")));
        for day in 0..2 * GRAPH_MEMO_CAP {
            let _ = db.graph_at(&format!("2027-{day:05}"));
        }
        let memo = db.graphs.0.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(memo.len() <= GRAPH_MEMO_CAP);
    }

    /// The same prefix drives `graph_at`, so a chain must see exactly the edges
    /// in effect — no more, no fewer — at a date sitting between directives.
    #[test]
    fn in_effect_bounds_the_price_graph_at_a_mid_series_date() {
        let db = PriceDb::build(&[
            price("2024-01-01", "GBP", amount("EUR", 120, 2)),
            price("2024-01-01", "EUR", amount("$", 110, 2)),
            price("2026-01-01", "EUR", amount("$", 200, 2)),
        ]);
        assert_eq!(rate(&db, "GBP", "$", "2025-06-30"), Some(Dec::new(132, 2)));
        assert_eq!(rate(&db, "GBP", "$", "2026-01-01"), Some(Dec::new(240, 2)));
        assert_eq!(rate(&db, "GBP", "$", "2023-12-31"), None);
    }

    #[test]
    fn lookup_in_skips_other_targets() {
        let db = PriceDb::build(&directives());
        assert_eq!(
            db.lookup_in(&c("EUR"), &c("$"), "2026-06-30")
                .unwrap()
                .quantity,
            Dec::new(116, 2)
        );
        assert_eq!(
            db.lookup_in(&c("EUR"), &c("GBP"), "2026-06-30")
                .unwrap()
                .quantity,
            Dec::new(85, 2)
        );
        assert!(db.lookup_in(&c("EUR"), &c("GBP"), "2026-06-29").is_none());
        assert!(db.lookup_in(&c("AAPL"), &c("GBP"), "2026-07-08").is_none());
    }

    #[test]
    fn base_commodity_most_frequent_then_lexical() {
        assert_eq!(
            PriceDb::build(&directives()).base_commodity(),
            Some(&c("$"))
        );
        let tie = vec![
            price("2026-01-01", "EUR", amount("GBP", 85, 2)),
            price("2026-01-02", "AAPL", amount("$", 25500, 2)),
        ];
        assert_eq!(PriceDb::build(&tie).base_commodity(), Some(&c("$")));
        assert_eq!(PriceDb::build(&[]).base_commodity(), None);
    }

    /// One walk answers what a walk per commodity does: the union of each
    /// commodity's targets, never a commodity reached only from itself.
    #[test]
    fn connected_targets_is_the_union_of_value_targets() {
        let directives = vec![
            price("2026-01-01", "EUR", amount("$", 110, 2)),
            price("2026-01-01", "AAPL", amount("$", 20000, 2)),
            price("2026-01-01", "GBP", amount("CHF", 115, 2)),
        ];
        let db = PriceDb::build(&directives);
        let every: BTreeSet<Commodity> = ["$", "EUR", "AAPL", "GBP", "CHF", "XYZ"]
            .iter()
            .map(|symbol| c(symbol))
            .collect();
        let sets: [&[&str]; 6] = [
            &["EUR"],
            &["$"],
            &["$", "EUR"],
            &["EUR", "GBP"],
            &["XYZ"],
            &["AAPL", "CHF", "XYZ"],
        ];
        for set in sets {
            let held: BTreeSet<Commodity> = set.iter().map(|symbol| c(symbol)).collect();
            let union: BTreeSet<Commodity> = db
                .value_targets(&held)
                .into_values()
                .flatten()
                .filter(|reached| every.contains(reached))
                .collect();
            assert_eq!(db.connected_targets(&held, &every), union, "{set:?}");
        }
        assert!(
            !db.connected_targets(&BTreeSet::from([c("$")]), &every)
                .contains(&c("$")),
            "a commodity is no target of itself"
        );
    }

    /// The prices inferred from `text` read as hledger reads it (lots,
    /// inferred costs), as `(date, commodity, unit price, price commodity)`,
    /// forward directions only.
    fn inferred_from(text: &str) -> Vec<(String, String, Dec, String)> {
        let raw = crate::parse::parse_journal(text, "t.journal").expect("parses");
        let served = crate::pipeline::processed_journal(&raw, false);
        infer_market_prices(&served.transactions)
            .expect("no overflow")
            .into_iter()
            .filter(|p| p.commodity.0 != "$")
            .map(|p| {
                (
                    p.date,
                    p.commodity.0,
                    p.price.quantity.normalized(),
                    p.price.commodity.0,
                )
            })
            .collect()
    }

    fn priced(date: &str, commodity: &str, price: i128) -> (String, String, Dec, String) {
        (
            date.to_string(),
            commodity.to_string(),
            Dec::new(price, 0),
            "$".to_string(),
        )
    }

    /// Which costs hledger 2.0.99 values with under `--infer-market-prices`,
    /// each seen in `bal -V --infer-market-prices` against a `P` directive
    /// of $150 on 2026-01-15: a later inferred price wins, an ignored one
    /// leaves the $150.
    #[test]
    fn prices_come_from_paid_costs_not_lot_bases() {
        const LOTS: &str = "commodity BTC  ; lots: FIFO\n\n";
        // A fee paid in kind: lot tracking prices the disposal at its basis
        // (`_atcost-disposal`), and `-V` still shows the fee at $150.
        let in_kind = format!(
            "{LOTS}2026-01-01 Buy\n    assets:w1  2 BTC @ $100\n    equity:o\n\n\
             2026-02-01 Fee\n    assets:w1  -0.1 BTC\n    expenses:fees  0.1 BTC\n"
        );
        assert_eq!(inferred_from(&in_kind), [priced("2026-01-01", "BTC", 100)]);
        // A transfer carries its basis, but is no trade.
        let transfer = format!(
            "{LOTS}2026-01-01 Buy\n    assets:w1  2 BTC @ $100\n    equity:o\n\n\
             2026-02-01 Move\n    assets:w1  -2 BTC\n    assets:w2  2 BTC\n"
        );
        assert_eq!(inferred_from(&transfer), [priced("2026-01-01", "BTC", 100)]);
        // A basis with no `@`: hledger main reports no cost (`acost` null).
        let basis_only =
            format!("{LOTS}2026-01-01 Buy\n    assets:w1  2 BTC {{$100}}\n    equity:o\n");
        assert_eq!(inferred_from(&basis_only), []);
        // A sale's own price counts, lots or not.
        let sale = format!(
            "{LOTS}2026-01-01 Buy\n    assets:w1  2 BTC {{$100}}\n    equity:o\n\n\
             2026-02-01 Sell\n    assets:w1  -1 BTC {{$100}} @ $120\n    assets:cash  $120\n    \
             revenues:gain\n"
        );
        assert_eq!(inferred_from(&sale), [priced("2026-02-01", "BTC", 120)]);
        // A zero amount at a unit price records a price; at a total it can't.
        let zero = "2026-01-15 p\n    assets:w  0 BTC @ $150\n    equity:o\n\n\
                    2026-01-16 p\n    assets:w  0 BTC @@ $150\n    equity:o\n";
        assert_eq!(inferred_from(zero), [priced("2026-01-15", "BTC", 150)]);
        // A cost inferred for an entry in two commodities counts.
        let conversion = "2026-02-01 Convert\n    assets:eur  100 EUR\n    assets:usd  $-110\n";
        assert_eq!(
            inferred_from(conversion),
            [(
                "2026-02-01".to_string(),
                "EUR".to_string(),
                Dec::new(11, 1),
                "$".to_string()
            )]
        );
        // A total that doesn't divide evenly keeps its places (hledger shows
        // `P 2026-02-01 EUR $0.33333333`), never rounding to the total's.
        let third = "2026-02-01 x\n    assets:eur  3 EUR @@ $1\n    assets:usd\n";
        assert_eq!(
            inferred_from(third)[0].2,
            Dec::new(3_333_333_333_333_333, INFERRED_PRICE_PLACES)
        );
    }

    /// A unit alias is a conversion: TOK shows as kTOK (and on through a
    /// chain to $), and the plain alias (`minutes`) is no target.
    #[test]
    fn unit_aliases_are_conversion_targets() {
        let journal = crate::parse::parse_journal(
            "commodity 1,000. TOK\n  ; alias: 1e-3 kTOK\ncommodity 1.00 MIN\n  ; alias: minutes\n\
             P 2026-01-01 kTOK $0.01\n\n2026-01-02 x\n  (a)  2000 TOK\n",
            "t.journal",
        )
        .expect("parses");
        let prices = crate::reports::ReportPrices::new(
            &journal.transactions,
            &journal.prices,
            &journal.commodity_aliases,
        )
        .expect("prices");
        let db = prices.db();
        let targets = db.value_targets([&c("TOK"), &c("MIN")]);
        assert!(targets[&c("TOK")].contains(&c("kTOK")) && targets[&c("TOK")].contains(&c("$")));
        assert!(
            targets[&c("MIN")].is_empty(),
            "a plain alias is no conversion"
        );
        let mut ma = MixedAmount::new();
        ma.accumulate(&c("TOK"), Dec::new(2000, 0)).unwrap();
        assert_eq!(
            value_at(&ma, &c("kTOK"), db, "2026-01-15", None).unwrap(),
            Dec::new(2, 0)
        );
        assert_eq!(
            value_at(&ma, &c("$"), db, "2026-01-15", None).unwrap(),
            Dec::new(2, 2)
        );
    }

    #[test]
    fn value_at_converts_and_passes_target_through() {
        let db = PriceDb::build(&directives());
        let mut ma = MixedAmount::new();
        ma.accumulate(&c("$"), Dec::new(1000, 2)).unwrap();
        ma.accumulate(&c("EUR"), Dec::new(20000, 2)).unwrap();
        // 10.00 + 200 EUR × $1.10 = 10.00 + 220.0000 = $230, kept at scale 4.
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2026-01-15", None).unwrap(),
            Dec::new(2300000, 4)
        );
    }

    #[test]
    fn value_at_skips_unpriced_and_dedupes_meta() {
        let db = PriceDb::build(&directives());
        let mut ma = MixedAmount::new();
        ma.accumulate(&c("DOGE"), Dec::new(5, 0)).unwrap();
        ma.accumulate(&c("EUR"), Dec::new(10000, 2)).unwrap();
        ma.accumulate(&c("AAPL"), Dec::new(10, 0)).unwrap(); // priced in $ but asOf predates all directives
        let mut meta = ValuationMeta::default();
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2024-01-01", Some(&mut meta)).unwrap(),
            Dec::new(0, 0)
        );
        // Encounter order is lexical (BTreeMap), unlike the TS insertion-ordered
        // Map; the set is identical and the report layer sorts anyway.
        assert_eq!(meta.unpriced, vec![c("AAPL"), c("DOGE"), c("EUR")]);
        // Second pass does not duplicate.
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2024-01-01", Some(&mut meta)).unwrap(),
            Dec::new(0, 0)
        );
        assert_eq!(meta.unpriced, vec![c("AAPL"), c("DOGE"), c("EUR")]);
    }

    #[test]
    fn value_at_without_meta() {
        let db = PriceDb::build(&directives());
        let mut ma = MixedAmount::new();
        ma.accumulate(&c("DOGE"), Dec::new(5, 0)).unwrap();
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2026-07-08", None).unwrap(),
            Dec::new(0, 0)
        );
    }

    /// The rate one unit of `from` fetches in `to`, through the graph at
    /// `as_of` — the unit under test for every chain case below.
    fn rate(db: &PriceDb, from: &str, to: &str, as_of: &str) -> Option<Dec> {
        db.graph_at(as_of)
            .rate(&c(from), &c(to))
            .expect("rate math does not overflow")
    }

    /// Commodity aliases are fixed rates, the last resort of a search: amounts
    /// can be shown in an alias, and a price written in one (here `J`, an
    /// alias of `kJ`, so the price reads as 0.05 kJ) still reaches it.
    #[test]
    fn commodity_aliases_convert_when_prices_cannot() {
        let journal = crate::parse_journal(
            "commodity 1,000.0 kJ ; alias: 1e3 J\ncommodity 1. TOK ; alias: 1e-3 kTOK\n\
             commodity 1.00 hrs ; alias: 60 min\nP 2026-01-01 TOK 50 J\n",
            "x.journal",
        )
        .unwrap();
        let db = PriceDb::from_table(&journal.prices);
        let value = |commodity: &str, qty: Dec, target: &str| {
            let ma = MixedAmount::single(c(commodity), qty);
            value_at(&ma, &c(target), &db, "2026-02-01", None).unwrap()
        };
        // hledger: `bal -X J` on 10 TOK => 500.0 J; `-X kJ` => 0.5 kJ;
        // `-X min` on 1.5 hrs => 90.00 min. `-X kTOK` shows 0.01 kTOK as `0`.
        assert_eq!(value("TOK", Dec::new(10, 0), "J"), Dec::new(500, 0));
        assert_eq!(value("TOK", Dec::new(10, 0), "kJ"), Dec::new(5, 1));
        assert_eq!(value("hrs", Dec::new(15, 1), "min"), Dec::new(90, 0));
        assert_eq!(value("TOK", Dec::new(10, 0), "kTOK"), Dec::new(1, 2));
        // Never a default valuation commodity.
        assert_eq!(db.base_candidates(), [c("kJ")]);
    }

    /// An alias never changes a conversion market prices can make: with a
    /// price between a commodity and its alias, the price wins.
    #[test]
    fn a_market_price_wins_over_an_alias_rate() {
        let table = PriceTable::from(&[price("2026-01-01", "hrs", amount("min", 50, 0))][..])
            .with_alias_rates(vec![AliasRate {
                canonical: c("hrs"),
                alias: c("min"),
                per_canonical: Dec::new(60, 0),
            }]);
        let db = PriceDb::from_table(&table);
        assert_eq!(rate(&db, "hrs", "min", "2026-02-01"), Some(Dec::new(50, 0)));
        // Before the price, the alias rate converts.
        assert_eq!(rate(&db, "hrs", "min", "2025-12-01"), Some(Dec::new(60, 0)));
    }

    /// `P GBP 1.20 EUR` + `P EUR $1.10` prices GBP in `$` at 1.32 even though no
    /// directive mentions the pair (RPT-3).
    #[test]
    fn rate_chains_through_an_intermediate_commodity() {
        let db = PriceDb::build(&[
            price("2026-01-01", "GBP", amount("EUR", 120, 2)),
            price("2026-01-02", "EUR", amount("$", 110, 2)),
        ]);
        // hledger: `bal --value=end,'$'` on 100.00 GBP => $132.00.
        assert_eq!(rate(&db, "GBP", "$", "2026-02-01"), Some(Dec::new(132, 2)));
        let ma = MixedAmount::single(c("GBP"), Dec::new(10000, 2));
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2026-02-01", None).unwrap(),
            Dec::new(1_320_000, 4)
        );
    }

    /// Three hops compose, and the chain rate keeps hledger's scale rule
    /// (normalized product, padded back to the widest edge scale).
    #[test]
    fn rate_chains_three_hops() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("B", 2, 0)),
            price("2026-01-01", "B", amount("C", 3, 0)),
            price("2026-01-01", "C", amount("D", 5, 0)),
        ]);
        // hledger: 7 A --value=end,D => 210 D.
        assert_eq!(rate(&db, "A", "D", "2026-02-01"), Some(Dec::new(30, 0)));
        let ma = MixedAmount::single(c("A"), Dec::new(7, 0));
        assert_eq!(
            value_at(&ma, &c("D"), &db, "2026-02-01", None).unwrap(),
            Dec::new(210, 0)
        );
    }

    /// Only `A→B` and `C→B` exist, so reaching C needs the REVERSED `B→C` edge.
    #[test]
    fn rate_uses_a_reverse_edge_when_no_forward_chain_exists() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("B", 2, 0)),
            price("2026-01-01", "C", amount("B", 4, 0)),
        ]);
        // hledger: chain A>B 2, B>C 0.25 => 10 A --value=end,C => 5 C.
        assert_eq!(rate(&db, "A", "C", "2026-02-01"), Some(Dec::new(50, 2)));
    }

    /// A value read through a price backwards divides by it: `3000 $` at
    /// `P € $1.20` is exactly `€2500` (hledger 2.0.99, `print -X €`), where
    /// the rounded reciprocal would give `€2499.9999999`.
    #[test]
    fn value_divides_by_a_price_read_backwards() {
        let db = PriceDb::build(&[price("2026-01-01", "€", amount("$", 120, 2))]);
        let graph = db.graph_at("2026-02-01");
        let value = |quantity: Dec| {
            graph
                .value(quantity, &c("$"), &c("€"), 12)
                .unwrap()
                .expect("a chain")
        };
        assert_eq!(
            value(Dec::new(3000, 0)),
            Converted {
                quantity: Dec::new(2500, 0),
                exact: true
            }
        );
        // 100/1.20 doesn't end: rounded at the places asked for.
        assert_eq!(
            value(Dec::new(100, 0)),
            Converted {
                quantity: Dec::new(83_333_333_333_333, 12),
                exact: false
            }
        );
        // The rate itself is still the rounded reciprocal.
        assert_eq!(
            rate(&db, "$", "€", "2026-02-01"),
            Some(Dec::new(8_333_333_333, 10))
        );
    }

    /// Prices as written multiply and those read backwards divide, along
    /// one chain; a commodity with no chain has no value; a zero price
    /// read backwards values to zero, as hledger reverses it.
    #[test]
    fn value_follows_the_chain_rate_takes() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("B", 2, 0)),
            price("2026-01-01", "C", amount("B", 3, 0)),
            price("2026-01-01", "Z", amount("B", 0, 0)),
        ]);
        let graph = db.graph_at("2026-02-01");
        assert_eq!(
            graph.value(Dec::new(9, 0), &c("A"), &c("C"), 12).unwrap(),
            Some(Converted {
                quantity: Dec::new(6, 0),
                exact: true
            })
        );
        assert_eq!(
            graph.value(Dec::new(1, 0), &c("A"), &c("Q"), 12).unwrap(),
            None
        );
        assert_eq!(
            graph.value(Dec::new(5, 0), &c("B"), &c("Z"), 12).unwrap(),
            Some(Converted {
                quantity: Dec::zero(),
                exact: true
            })
        );
        assert_eq!(
            graph.value(Dec::new(5, 0), &c("A"), &c("A"), 12).unwrap(),
            None
        );
    }

    /// A forward chain of ANY length beats a one-hop reverse: `A→B→C` (6) is
    /// taken over `1/(C→A)` (0.2).
    #[test]
    fn rate_prefers_a_forward_chain_over_a_reverse_edge() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("B", 2, 0)),
            price("2026-01-01", "B", amount("C", 3, 0)),
            price("2026-01-01", "C", amount("A", 5, 0)),
        ]);
        // hledger: 1 A --value=end,C => 6 C (not 0.2).
        assert_eq!(rate(&db, "A", "C", "2026-02-01"), Some(Dec::new(6, 0)));
    }

    /// Equal-length forward chains resolve by edge order — `(from, to)`
    /// ascending — NOT by the order the directives were declared.
    #[test]
    fn equal_length_chains_break_the_tie_by_commodity_order() {
        // X>M>Z = 2×5 = 10 ; X>N>Z = 3×7 = 21. hledger picks 10 either way.
        let m_first = vec![
            price("2026-01-01", "X", amount("M", 2, 0)),
            price("2026-01-01", "X", amount("N", 3, 0)),
            price("2026-01-01", "M", amount("Z", 5, 0)),
            price("2026-01-01", "N", amount("Z", 7, 0)),
        ];
        let n_first: Vec<PriceDirective> = m_first.iter().rev().cloned().collect();
        for directives in [m_first, n_first] {
            let db = PriceDb::build(&directives);
            assert_eq!(rate(&db, "X", "Z", "2026-02-01"), Some(Dec::new(10, 0)));
        }
    }

    /// The same tie-break holds for reverse edges: they keep the order of the
    /// forward edges they came from.
    #[test]
    fn equal_length_reverse_chains_break_the_tie_the_same_way() {
        let db = PriceDb::build(&[
            price("2026-01-01", "N", amount("A", 4, 0)),
            price("2026-01-01", "N", amount("Z", 7, 0)),
            price("2026-01-01", "M", amount("A", 2, 0)),
            price("2026-01-01", "M", amount("Z", 5, 0)),
        ]);
        // hledger: A>M 0.5, M>Z 5 => 2.5 (not A>N>Z = 0.25×7 = 1.75).
        assert_eq!(rate(&db, "A", "Z", "2026-02-01"), Some(Dec::new(25, 1)));
    }

    /// Every forward edge is tried before every reverse edge at the same depth,
    /// so `A>F>Z` (a forward hop then a reverse hop) wins over `A>R>Z` (a
    /// reverse hop then a forward hop).
    #[test]
    fn forward_edges_are_extended_before_reverse_edges() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("F", 2, 0)),
            price("2026-01-01", "Z", amount("F", 5, 0)),
            price("2026-01-01", "R", amount("A", 3, 0)),
            price("2026-01-01", "R", amount("Z", 7, 0)),
        ]);
        // hledger: A>F 2, F>Z 0.2 => 0.4 (not A>R 1/3, R>Z 7 => 2.333…).
        assert_eq!(rate(&db, "A", "Z", "2026-02-01"), Some(Dec::new(4, 1)));
    }

    /// One edge of the oracle's graph: one `from` is worth `rate` `to`.
    #[derive(Debug, Clone, Copy)]
    struct OracleEdge {
        from: usize,
        to: usize,
        rate: Dec,
    }

    /// hledger's `pricesShortestPath` as it was ported before the search went
    /// breadth-first: enumerate every simple path level by level, extending
    /// each partial path by its end node's still-unused edges in edge-list
    /// order, and take the left-most complete path of the first complete
    /// length. Kept only as the oracle for [`PriceGraph::shortest_path`].
    fn enumerated_path(start: usize, end: usize, edges: &[OracleEdge]) -> Option<Vec<usize>> {
        let mut frontier: Vec<(Vec<usize>, Vec<usize>)> =
            vec![(Vec::new(), (0..edges.len()).collect())];
        loop {
            let mut extended = Vec::new();
            for (path, unused) in &frontier {
                let path_end = path.last().map_or(start, |&i| edges[i].to);
                let (out, rest): (Vec<usize>, Vec<usize>) =
                    unused.iter().partition(|&&i| edges[i].from == path_end);
                for step in out {
                    let path: Vec<usize> = path.iter().copied().chain([step]).collect();
                    let visited: Vec<usize> = std::iter::once(start)
                        .chain(path.iter().map(|&i| edges[i].to))
                        .collect();
                    let unused = rest
                        .iter()
                        .copied()
                        .filter(|&i| !visited.contains(&edges[i].to))
                        .collect();
                    extended.push((path, unused));
                }
            }
            if extended.is_empty() {
                return None;
            }
            if let Some((path, _)) = extended
                .iter()
                .find(|(path, _)| path.last().is_some_and(|&i| edges[i].to == end))
            {
                return Some(path.clone());
            }
            frontier = extended;
        }
    }

    /// The breadth-first [`shortest_path`] picks EXACTLY the chain the
    /// exhaustive enumeration does — same length, same tie-break — on a few
    /// thousand dense random graphs, self-loops and two-way pairs included.
    /// Each edge gets a distinct rate, so equal rate lists mean equal chains.
    #[test]
    fn breadth_first_search_picks_the_enumerated_chain() {
        let mut state: u64 = 0x5EED;
        let mut next = |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % n
        };
        for _ in 0..3_000 {
            let nodes = 2 + usize::try_from(next(6)).unwrap_or(0);
            let density = 1 + next(4);
            let pairs: BTreeSet<(usize, usize)> = (0..nodes)
                .flat_map(|from| (0..nodes).map(move |to| (from, to)))
                .filter(|_| next(5) < density)
                .collect();
            let edges: Vec<OracleEdge> = pairs
                .iter()
                .zip(1..)
                .map(|(&(from, to), rate)| OracleEdge {
                    from,
                    to,
                    rate: Dec::new(rate, 0),
                })
                .collect();
            // Single-digit node names sort like their ids, so the table's
            // `(from, to)` pair order is the oracle's edge order.
            let name = |node: usize| format!("N{node}");
            let db = PriceDb::build(
                &edges
                    .iter()
                    .map(|edge| {
                        let price = Amount {
                            quantity: edge.rate,
                            ..amount(&name(edge.to), 0, 0)
                        };
                        super::super::test_support::price("2026-01-01", &name(edge.from), price)
                    })
                    .collect::<Vec<_>>(),
            );
            let graph = db.graph_at("2026-01-01");
            for start in 0..nodes {
                for end in (0..nodes).filter(|&end| end != start) {
                    let expected = enumerated_path(start, end, &edges)
                        .map(|path| path.iter().map(|&i| edges[i].rate).collect::<Vec<_>>());
                    assert_eq!(
                        graph.forward_chain(&c(&name(start)), &c(&name(end))),
                        expected,
                        "{start}->{end} over {pairs:?}"
                    );
                }
            }
        }
    }

    /// A cycle in the price graph terminates instead of looping, and an
    /// unreachable target is still reported as unpriced.
    #[test]
    fn a_cycle_terminates_and_an_unreachable_target_is_unpriced() {
        let db = PriceDb::build(&[
            price("2026-01-01", "A", amount("B", 2, 0)),
            price("2026-01-01", "B", amount("C", 3, 0)),
            price("2026-01-01", "C", amount("A", 5, 0)),
        ]);
        assert_eq!(rate(&db, "A", "ZZZ", "2026-02-01"), None);
        let ma = MixedAmount::single(c("A"), Dec::new(1, 0));
        let mut meta = ValuationMeta::default();
        assert_eq!(
            value_at(&ma, &c("ZZZ"), &db, "2026-02-01", Some(&mut meta)).unwrap(),
            Dec::zero()
        );
        assert_eq!(meta.unpriced, vec![c("A")]);
    }

    /// A chain is only built from prices already in effect: a directive dated
    /// after `as_of` cannot complete one.
    #[test]
    fn a_chain_needs_every_hop_in_effect_at_as_of() {
        let db = PriceDb::build(&[
            price("2026-01-01", "GBP", amount("EUR", 120, 2)),
            price("2026-03-01", "EUR", amount("$", 110, 2)),
        ]);
        assert_eq!(rate(&db, "GBP", "$", "2026-02-01"), None);
        assert_eq!(rate(&db, "GBP", "$", "2026-03-01"), Some(Dec::new(132, 2)));
    }

    /// A direct price is a one-hop chain, so it must come back bit-for-bit —
    /// same mantissa AND same scale as the directive (goldens depend on it).
    #[test]
    fn a_direct_price_is_returned_unchanged() {
        let db = PriceDb::build(&directives());
        let direct = rate(&db, "EUR", "$", "2026-01-15").unwrap();
        assert_eq!(direct.mantissa, 110);
        assert_eq!(direct.places, 2);
    }

    #[test]
    fn reverse_rate_is_exact_when_it_terminates_and_rounded_otherwise() {
        assert_eq!(reverse_rate(Dec::new(5, 3)), Some(Dec::new(200, 0))); // 1/0.005
        assert_eq!(reverse_rate(Dec::new(4, 0)), Some(Dec::new(25, 2))); // 1/4
        // 1/220 has a prime factor of 11 — hledger carries it to `Data.Decimal`'s
        // 255-place ceiling, we round half-even at MAX_RATE_PLACES.
        assert_eq!(
            reverse_rate(Dec::new(22000, 2)),
            Some(Dec::new(45_454_545, 10))
        );
        assert_eq!(
            reverse_rate(Dec::new(3, 0)),
            Some(Dec::new(3_333_333_333, 10))
        );
        assert_eq!(reverse_rate(Dec::new(-2, 0)), Some(Dec::new(-5, 1)));
        // hledger's `marketPriceReverse` maps a zero rate to a zero rate.
        assert_eq!(reverse_rate(Dec::zero()), Some(Dec::zero()));
    }

    /// A `@@` total keeps enough places that `unit × qty` gives back the total,
    /// as hledger's `Data.Decimal` division does; one that divides evenly reads
    /// as it always has.
    #[test]
    fn a_total_cost_keeps_the_places_its_unit_price_needs() {
        // `$1,850.00 @@ €1,700.00`: 1700/1850 never terminates.
        let unit = per_unit_from_total(Dec::new(1700, 0), Dec::new(185_000, 2)).expect("fits");
        assert_eq!(unit, Dec::new(9_189_189_189, 10));
        let back = unit
            .mul(Dec::new(185_000, 2))
            .expect("fits")
            .rounded_even(2);
        assert_eq!(back, Dec::new(170_000, 2));
        // Even divisions keep the places they had: `$2,000.00 @@ €1,700.00`.
        assert_eq!(
            per_unit_from_total(Dec::new(1700, 0), Dec::new(200_000, 2)),
            Ok(Dec::new(85, 2))
        );
        assert_eq!(
            per_unit_from_total(Dec::new(-30_000, 2), Dec::new(-3, 0)),
            Ok(Dec::new(-10_000, 2))
        );
        // More places written than MAX_RATE_PLACES are never cut.
        assert_eq!(
            per_unit_from_total(Dec::new(1, 6), Dec::new(3, 6)),
            Ok(Dec::new(333_333_333_333, 12))
        );
    }

    /// The MEDIUM half of RPT-3: `10 AAPL @ $220.00` must value the `-$2,200.00`
    /// cash leg back into AAPL instead of dropping it.
    #[test]
    fn a_non_terminating_reciprocal_still_values_the_cash_leg() {
        let txns = vec![txn(
            1,
            "2026-01-05",
            vec![
                (
                    "assets:broker",
                    vec![unit_cost("AAPL", 10, 0, "$", 22000, 2)],
                ),
                ("assets:cash", vec![usd(-220_000)]),
            ],
        )];
        let db = PriceDb::build(&infer_market_prices(&txns).unwrap());
        let mut ma = MixedAmount::single(c("AAPL"), Dec::new(10, 0));
        ma.accumulate(&c("$"), Dec::new(-220_000, 2)).unwrap();
        let mut meta = ValuationMeta::default();
        let value = value_at(&ma, &c("AAPL"), &db, "2026-02-01", Some(&mut meta)).unwrap();
        // hledger nets these to 0 (its 255-place 1/220 leaves ~1e-250); ours
        // leaves the MAX_RATE_PLACES residue, well under any display precision.
        assert!(meta.unpriced.is_empty());
        assert!(value.abs().unwrap() < Dec::new(1, 6));
    }

    #[test]
    fn exact_reciprocal_terminating_and_not() {
        assert_eq!(exact_reciprocal(Dec::new(5, 3)), Some(Dec::new(200, 0))); // 1/0.005
        assert_eq!(exact_reciprocal(Dec::new(2, 0)), Some(Dec::new(5, 1))); // 1/2 = 0.5
        assert_eq!(exact_reciprocal(Dec::new(4, 0)), Some(Dec::new(25, 2))); // 1/4 = 0.25
        assert_eq!(exact_reciprocal(Dec::new(8, 0)), Some(Dec::new(125, 3))); // 1/8 = 0.125
        assert_eq!(exact_reciprocal(Dec::new(3, 0)), None); // 1/3 never terminates
        assert_eq!(exact_reciprocal(Dec::new(22000, 2)), None); // 1/220 (factor 11)
        assert_eq!(exact_reciprocal(Dec::zero()), None);
    }

    fn gld_gift() -> Vec<crate::model::Transaction> {
        // The fixture's GLD gift: the GLD lot has no cost, the equity leg prices
        // $ in GLD (`$-1,000.00 @ 0.005 GLD`).
        vec![txn(
            2,
            "2025-08-20",
            vec![
                ("assets:broker:gld", vec![amount("GLD", 5, 0)]),
                (
                    "equity:transfers",
                    vec![unit_cost("$", -100_000, 2, "GLD", 5, 3)],
                ),
            ],
        )]
    }

    #[test]
    fn infers_forward_and_reverse_from_costs() {
        let mut txns = vec![txn(
            1,
            "2024-09-16",
            vec![
                (
                    "assets:broker",
                    vec![unit_cost("AAPL", 10, 0, "$", 22000, 2)],
                ),
                ("assets:cash", vec![usd(-220_000)]),
            ],
        )];
        txns.extend(gld_gift());
        let inferred = infer_market_prices(&txns).unwrap();

        // AAPL forward (1/220 does not terminate → no reverse), then the GLD
        // gift's $→GLD forward and its GLD→$ reverse. Journal order.
        assert_eq!(inferred.len(), 3);
        assert_eq!(inferred[0].commodity, c("AAPL"));
        assert_eq!(inferred[0].date, "2024-09-16");
        assert_eq!(inferred[0].price.commodity, c("$"));
        assert_eq!(inferred[0].price.quantity, Dec::new(22000, 2));
        assert_eq!(inferred[1].commodity, c("$"));
        assert_eq!(inferred[1].price.commodity, c("GLD"));
        assert_eq!(inferred[1].price.quantity, Dec::new(5, 3));
        assert_eq!(inferred[2].commodity, c("GLD"));
        assert_eq!(inferred[2].price.commodity, c("$"));
        assert_eq!(inferred[2].price.quantity, Dec::new(200, 0));
    }

    #[test]
    fn inferred_reverse_values_a_cost_denominator_commodity() {
        let db = PriceDb::build(&infer_market_prices(&gld_gift()).unwrap());
        let ma = MixedAmount::single(c("GLD"), Dec::new(5, 0));
        // 5 GLD × $200 (= 1/0.005) = $1000, exact.
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2026-01-01", None).unwrap(),
            Dec::new(1000, 0)
        );
    }

    #[test]
    fn cost_prices_are_forward_only() {
        let inferred = infer_cost_prices(&gld_gift()).unwrap();
        // `$-1,000.00 @ 0.005 GLD` prices $ in GLD, and only that: GLD is
        // reached through the graph's reversed edge, never as a target of $.
        assert_eq!(inferred.len(), 1);
        assert_eq!(inferred[0].commodity, c("$"));
        assert_eq!(inferred[0].price.commodity, c("GLD"));
        let db = PriceDb::build(&inferred);
        let ma = MixedAmount::single(c("GLD"), Dec::new(5, 0));
        assert_eq!(
            value_at(&ma, &c("$"), &db, "2026-01-01", None).unwrap(),
            Dec::new(1000, 0)
        );
    }

    #[test]
    fn a_route_names_every_price_on_its_chain() {
        let db = PriceDb::layered([
            PriceLayer::all(PriceTable::from(
                [price("2026-03-01", "SAP", amount("EUR", 17000, 2))].as_slice(),
            )),
            PriceLayer::all(PriceTable::from(
                [
                    price("2026-01-01", "EUR", amount("$", 108, 2)),
                    price("2026-01-01", "$", amount("INR", 8300, 2)),
                ]
                .as_slice(),
            )),
        ]);
        let route = db
            .route(&c("SAP"), &c("INR"), "2026-06-30")
            .unwrap()
            .expect("SAP → EUR → $ → INR");
        assert_eq!(
            route.rate,
            Dec::new(17000, 2)
                .mul(Dec::new(108, 2))
                .unwrap()
                .mul(Dec::new(8300, 2))
                .unwrap()
        );
        let named: Vec<(usize, &str, &str, &str)> = route
            .used
            .iter()
            .map(|used| {
                (
                    used.layer,
                    used.commodity.0.as_str(),
                    used.target.0.as_str(),
                    used.date.as_str(),
                )
            })
            .collect();
        assert_eq!(
            named,
            vec![
                (0, "SAP", "EUR", "2026-03-01"),
                (1, "EUR", "$", "2026-01-01"),
                (1, "$", "INR", "2026-01-01"),
            ]
        );
        // A reversed hop names the price it read backwards.
        let back = db
            .route(&c("INR"), &c("$"), "2026-06-30")
            .unwrap()
            .expect("INR → $ through the reversed $ price");
        assert_eq!(back.used.len(), 1);
        assert_eq!(back.used[0].commodity, c("$"));
        assert_eq!(back.used[0].target, c("INR"));
        assert!(back.used[0].reversed);
        assert!(route.used.iter().all(|used| !used.reversed));
        assert_eq!(db.route(&c("SAP"), &c("SAP"), "2026-06-30").unwrap(), None);
        assert_eq!(db.route(&c("SAP"), &c("INR"), "2026-02-01").unwrap(), None);
    }

    #[test]
    fn latest_from_and_targets_from_skip_the_lower_layers() {
        let db = PriceDb::layered([
            PriceLayer::all(PriceTable::from(
                [price("2026-05-01", "VTI", amount("$", 25000, 2))].as_slice(),
            )),
            PriceLayer::all(PriceTable::from(
                [price("2026-01-15", "AAPL", amount("$", 18500, 2))].as_slice(),
            )),
        ]);
        assert_eq!(db.latest_from(&c("VTI"), "2026-06-30", 1), None);
        assert_eq!(
            db.latest_from(&c("VTI"), "2026-06-30", 0).map(|p| p.target),
            Some(c("$"))
        );
        assert_eq!(
            db.latest_from(&c("AAPL"), "2026-06-30", 1).map(|p| p.price),
            Some(Dec::new(18500, 2))
        );
        assert_eq!(db.targets_from(1), BTreeSet::from([c("$")]));
        assert!(db.targets_from(2).is_empty());
    }

    #[test]
    fn latest_from_where_skips_the_targets_it_refuses() {
        let db = PriceDb::layered([PriceLayer::all(PriceTable::from(
            [
                price("2026-01-01", "$", amount("INR", 8300, 2)),
                price("2026-02-01", "$", amount("GLD", 5, 3)),
            ]
            .as_slice(),
        ))]);
        assert_eq!(
            db.latest_from(&c("$"), "2026-06-30", 0).map(|p| p.target),
            Some(c("GLD"))
        );
        assert_eq!(
            db.latest_from_where(&c("$"), "2026-06-30", 0, |t| *t != c("GLD"))
                .map(|p| p.target),
            Some(c("INR"))
        );
    }

    #[test]
    fn latest_into_reads_the_newest_price_of_another_commodity_in_this_one() {
        let db = PriceDb::layered([
            PriceLayer::all(PriceTable::from(
                [price("2026-03-01", "€", amount("GLD", 4, 3))].as_slice(),
            )),
            PriceLayer::all(PriceTable::from(
                [
                    price("2025-08-20", "$", amount("GLD", 5, 3)),
                    price("2025-09-01", "POINTS", amount("GLD", 1, 4)),
                ]
                .as_slice(),
            )),
        ]);
        let into = db
            .latest_into(&c("GLD"), "2026-06-30", 1, |from| *from != c("POINTS"))
            .expect("the dollars' price in GLD");
        assert_eq!(
            (into.commodity, into.target, into.date.as_str(), into.price),
            (c("$"), c("GLD"), "2025-08-20", Dec::new(5, 3))
        );
        assert!(into.reversed);
        assert_eq!(into.layer, 1);
        // Before it, and in a layer with no such price, nothing.
        assert_eq!(db.latest_into(&c("GLD"), "2025-08-19", 1, |_| true), None);
        assert_eq!(db.latest_into(&c("GLD"), "2026-06-30", 2, |_| true), None);
        assert_eq!(db.latest_into(&c("VTI"), "2026-06-30", 1, |_| true), None);
    }
}
