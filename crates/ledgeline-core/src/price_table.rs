//! Compact, shared storage for a journal's `P` market-price directives.
//!
//! A journal can carry millions of `P` lines: a mutual-fund NAV history is one
//! price per fund per day, thousands of funds a day, for years. Held as
//! [`PriceDirective`]s that cost ~300 bytes and four heap allocations EACH (two
//! commodity `String`s, the date `String`, a full [`Amount`] and a `PathBuf`),
//! 5.9M prices took ~3.4 GB to load, and every report that built a
//! [`crate::reports::prices::PriceDb`] deep-cloned them all again.
//!
//! [`PriceTable`] interns what repeats — commodities, dates, styles, files —
//! and keeps each price as one 24-byte [`Row`]. Rows are grouped by
//! `(from, to)` pair, each pair's rows ascending by `(date, declaration)`, so
//! "the latest price of this pair on or before that date" is a binary search.
//! The table is immutable once built and shared through an [`Arc`]: cloning a
//! journal, or building a price database over it, never copies a row.
//!
//! Declaration order is not lost: every row keeps its sequence number, and
//! [`PriceTable::iter`] walks the rows in that order (the `/prices` wire and
//! anything that re-renders directives needs it).

use crate::decimal::Dec;
use crate::model::{Amount, AmountStyle, Commodity, PriceDirective};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// A journal's market prices, compact and cheaply clonable. See the module docs.
#[derive(Clone, Default)]
pub struct PriceTable(Arc<Inner>);

#[derive(Default, Clone)]
struct Inner {
    /// Every commodity on either side of a price, ascending; an id is a position.
    commodities: Vec<Commodity>,
    /// Every distinct price date, ascending; an id is a position, so comparing
    /// ids compares dates.
    dates: Vec<String>,
    /// Interned styles of the price amounts, each for ONE target commodity
    /// (so a declared style can restyle them without touching a row).
    styles: Vec<StyleEntry>,
    /// The files prices were declared in.
    files: Vec<PathBuf>,
    /// Quantities whose mantissa does not fit an `i64` (see [`Row::style`]).
    big: Vec<Dec>,
    /// Every price, grouped by pair (in [`Inner::pairs`] order), each pair's
    /// rows ascending by `(date, seq)`.
    rows: Vec<Row>,
    /// Every `(from, to)` pair, ascending — exactly hledger's price-graph edge
    /// order.
    pairs: Vec<Pair>,
    /// CSR offsets: `pairs[by_from[c]..by_from[c + 1]]` are the pairs from `c`.
    by_from: Vec<usize>,
    /// CSR offsets into `to_pairs`: the pairs INTO commodity `c`.
    by_to: Vec<usize>,
    /// Pair indices grouped by `to`, each group ascending by `from`.
    to_pairs: Vec<usize>,
    /// Row indices in declaration order, built on first use.
    declared: OnceLock<Vec<u32>>,
    /// The journal's commodity aliases as fixed exchange rates.
    alias_rates: Arc<[AliasRate]>,
}

/// A commodity alias as a fixed exchange rate: one `canonical` unit is
/// `per_canonical` `alias` units (`60` for `commodity hrs ; alias: 60 min`,
/// `1` for an alias with no quantity). hledger values with these only when
/// market prices can't convert (see `reports::prices::PriceGraph::rate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasRate {
    pub canonical: Commodity,
    pub alias: Commodity,
    pub per_canonical: Dec,
}

/// One price. 24 bytes; the pair it belongs to gives its commodities.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    /// Date id ([`Inner::dates`]).
    pub(crate) date: u32,
    /// Declaration sequence: position among all prices pushed.
    pub(crate) seq: u32,
    /// Style id ([`Inner::styles`]); [`BIG`] set when [`Row::mantissa`] is an
    /// index into [`Inner::big`] rather than the mantissa itself.
    style: u32,
    /// File id ([`Inner::files`]).
    file: u32,
    /// The quantity's mantissa (its places live with the style).
    mantissa: i64,
}

/// One interned price-amount style: the style, the quantity's places, and the
/// commodity the amounts are in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StyleEntry {
    style: AmountStyle,
    places: u32,
    target: u32,
}

/// Marks a [`Row::style`] whose quantity lives in [`Inner::big`].
const BIG: u32 = 1 << 31;

/// One `(from, to)` pair and its rows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pair {
    pub(crate) from: u32,
    pub(crate) to: u32,
    start: usize,
    end: usize,
}

impl PriceTable {
    /// How many prices the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.rows.len()
    }

    /// Whether the table holds no prices.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.rows.is_empty()
    }

    /// The table with `rates` as its commodity alias rates.
    #[must_use]
    pub fn with_alias_rates(mut self, rates: Vec<AliasRate>) -> PriceTable {
        Arc::make_mut(&mut self.0).alias_rates = rates.into();
        self
    }

    /// The commodity alias rates of the journal this table came from.
    #[must_use]
    pub fn alias_rates(&self) -> &[AliasRate] {
        &self.0.alias_rates
    }

    /// Every price, in declaration order.
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            inner: &self.0,
            order: self.declared().iter(),
        }
    }

    /// The `index`-th price in declaration order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<PriceRef<'_>> {
        let row = *self.declared().get(index)?;
        Some(self.0.at(row as usize))
    }

    /// `tables` one after another, as one table: each table's prices in its
    /// declaration order.
    #[must_use]
    pub fn concat<'a>(tables: impl IntoIterator<Item = &'a PriceTable>) -> PriceTable {
        let mut builder = PriceTableBuilder::default();
        for table in tables {
            builder.extend_from_table(table);
        }
        builder.finish()
    }

    /// Every price as an owned [`PriceDirective`], in declaration order. For
    /// small tables and tests; a large journal should read [`PriceTable::iter`].
    #[must_use]
    pub fn to_directives(&self) -> Vec<PriceDirective> {
        self.iter().map(|price| price.to_directive()).collect()
    }

    /// Every commodity on either side of a price, ascending.
    #[must_use]
    pub fn commodities(&self) -> &[Commodity] {
        &self.0.commodities
    }

    /// Every commodity some price prices (the `P` directive's own commodity),
    /// ascending.
    pub fn priced_commodities(&self) -> impl Iterator<Item = &Commodity> {
        self.0
            .commodities
            .iter()
            .enumerate()
            .filter(|(id, _)| self.0.by_from[id + 1] > self.0.by_from[*id])
            .map(|(_, commodity)| commodity)
    }

    /// Every distinct price amount style, in first-seen order.
    pub fn styles(&self) -> impl Iterator<Item = &AmountStyle> {
        self.0.styles.iter().map(|entry| &entry.style)
    }

    /// Every distinct price amount style with the commodity its amounts are
    /// in, in first-seen order: what a `P` directive's amount tells hledger
    /// about that commodity's style.
    pub fn target_styles(&self) -> impl Iterator<Item = (&Commodity, &AmountStyle)> {
        self.0
            .styles
            .iter()
            .map(|entry| (&self.0.commodities[entry.target as usize], &entry.style))
    }

    /// Restyle price amounts: `restyle(target, style)` returns the new style
    /// for amounts in `target` currently styled `style`, or `None` to keep it.
    /// Touches only the interned styles, never a row.
    pub fn restyle(&mut self, restyle: impl Fn(&Commodity, &AmountStyle) -> Option<AmountStyle>) {
        let changes: Vec<(usize, AmountStyle)> = self
            .0
            .styles
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                restyle(&self.0.commodities[entry.target as usize], &entry.style)
                    .filter(|style| *style != entry.style)
                    .map(|style| (index, style))
            })
            .collect();
        if changes.is_empty() {
            return;
        }
        // A freshly parsed table is not shared yet, so this does not copy.
        let inner = Arc::make_mut(&mut self.0);
        for (index, style) in changes {
            inner.styles[index].style = style;
        }
    }

    /// Rebuild the table through `edit`, one owned [`PriceDirective`] at a
    /// time, in declaration order. Streaming: only one directive exists at
    /// once.
    ///
    /// # Errors
    /// The first error `edit` returns.
    pub fn try_map<E>(
        &self,
        mut edit: impl FnMut(&mut PriceDirective) -> Result<(), E>,
    ) -> Result<PriceTable, E> {
        let mut builder = PriceTableBuilder::default();
        for price in self.iter() {
            let mut directive = price.to_directive();
            edit(&mut directive)?;
            builder.push_directive(&directive);
        }
        Ok(builder
            .finish()
            .with_alias_rates(self.alias_rates().to_vec()))
    }

    fn declared(&self) -> &[u32] {
        self.0.declared.get_or_init(|| {
            let mut order = vec![0u32; self.0.rows.len()];
            for (index, row) in self.0.rows.iter().enumerate() {
                // `seq` is a dense 0..len numbering, so every slot is written.
                if let Some(slot) = order.get_mut(row.seq as usize) {
                    *slot = u32::try_from(index).unwrap_or(u32::MAX);
                }
            }
            order
        })
    }

    // ----- crate-internal access for `reports::prices` -----

    /// The id of `commodity`, if any price mentions it.
    pub(crate) fn commodity_id(&self, commodity: &Commodity) -> Option<u32> {
        self.0
            .commodities
            .binary_search(commodity)
            .ok()
            .and_then(|id| u32::try_from(id).ok())
    }

    /// The commodity with id `id`.
    pub(crate) fn commodity(&self, id: u32) -> &Commodity {
        &self.0.commodities[id as usize]
    }

    /// The pairs FROM commodity `id`, ascending by `to`.
    pub(crate) fn pairs_from(&self, id: u32) -> &[Pair] {
        let id = id as usize;
        &self.0.pairs[self.0.by_from[id]..self.0.by_from[id + 1]]
    }

    /// The pairs INTO commodity `id`, ascending by `from`.
    pub(crate) fn pairs_to(&self, id: u32) -> impl Iterator<Item = &Pair> {
        let id = id as usize;
        self.0.to_pairs[self.0.by_to[id]..self.0.by_to[id + 1]]
            .iter()
            .map(|&pair| &self.0.pairs[pair])
    }

    /// Every pair, ascending by `(from, to)`.
    pub(crate) fn pairs(&self) -> &[Pair] {
        &self.0.pairs
    }

    /// `pair`'s rows, ascending by `(date, seq)`.
    pub(crate) fn rows(&self, pair: &Pair) -> &[Row] {
        &self.0.rows[pair.start..pair.end]
    }

    /// How many date ids are on or before `as_of`: a row is in effect at
    /// `as_of` exactly when its date id is below this.
    pub(crate) fn dates_through(&self, as_of: &str) -> u32 {
        let count = self.0.dates.partition_point(|date| date.as_str() <= as_of);
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// How many date ids are strictly before `cutoff`.
    pub(crate) fn dates_before(&self, cutoff: &str) -> u32 {
        let count = self.0.dates.partition_point(|date| date.as_str() < cutoff);
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// The price of `row` within `pair`, as a borrowed view.
    pub(crate) fn view<'a>(&'a self, pair: &'a Pair, row: &'a Row) -> PriceRef<'a> {
        PriceRef {
            inner: &self.0,
            pair,
            row,
        }
    }
}

impl Inner {
    /// The price at row index `index`.
    fn at(&self, index: usize) -> PriceRef<'_> {
        // The pair whose row range holds `index`: pairs tile `rows` in order.
        let pair = &self.pairs[self.pairs.partition_point(|pair| pair.end <= index)];
        PriceRef {
            inner: self,
            pair,
            row: &self.rows[index],
        }
    }
}

/// One price in a [`PriceTable`], borrowed.
#[derive(Clone, Copy)]
pub struct PriceRef<'a> {
    inner: &'a Inner,
    pair: &'a Pair,
    row: &'a Row,
}

impl<'a> PriceRef<'a> {
    /// The price date, `YYYY-MM-DD`.
    #[must_use]
    pub fn date(&self) -> &'a str {
        &self.inner.dates[self.row.date as usize]
    }

    /// The commodity being priced.
    #[must_use]
    pub fn commodity(&self) -> &'a Commodity {
        &self.inner.commodities[self.pair.from as usize]
    }

    /// The commodity it is priced in.
    #[must_use]
    pub fn target(&self) -> &'a Commodity {
        &self.inner.commodities[self.pair.to as usize]
    }

    /// The price per unit, in [`PriceRef::target`].
    #[must_use]
    pub fn quantity(&self) -> Dec {
        let places = self.inner.styles[(self.row.style & !BIG) as usize].places;
        if self.row.style & BIG == 0 {
            Dec::new(i128::from(self.row.mantissa), places)
        } else {
            usize::try_from(self.row.mantissa)
                .ok()
                .and_then(|index| self.inner.big.get(index))
                .copied()
                .unwrap_or_else(Dec::zero)
        }
    }

    /// The price amount's display style.
    #[must_use]
    pub fn style(&self) -> &'a AmountStyle {
        &self.inner.styles[(self.row.style & !BIG) as usize].style
    }

    /// The file the price was declared in.
    #[must_use]
    pub fn source_file(&self) -> &'a Path {
        &self.inner.files[self.row.file as usize]
    }

    /// The price as an owned [`Amount`].
    #[must_use]
    pub fn price(&self) -> Amount {
        Amount {
            commodity: self.target().clone(),
            quantity: self.quantity(),
            style: self.style().clone(),
            cost: None,
            lot: None,
            commodity_as_written: None,
        }
    }

    /// The price as an owned [`PriceDirective`].
    #[must_use]
    pub fn to_directive(&self) -> PriceDirective {
        PriceDirective {
            date: self.date().to_string(),
            commodity: self.commodity().clone(),
            price: self.price(),
            source_file: self.source_file().to_path_buf(),
        }
    }
}

impl std::fmt::Debug for PriceRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.to_directive().fmt(f)
    }
}

/// [`PriceTable::iter`]: every price in declaration order.
#[derive(Clone)]
pub struct Iter<'a> {
    inner: &'a Inner,
    order: std::slice::Iter<'a, u32>,
}

impl<'a> Iterator for Iter<'a> {
    type Item = PriceRef<'a>;

    fn next(&mut self) -> Option<PriceRef<'a>> {
        self.order.next().map(|&row| self.inner.at(row as usize))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.order.size_hint()
    }
}

impl DoubleEndedIterator for Iter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.order
            .next_back()
            .map(|&row| self.inner.at(row as usize))
    }
}

impl ExactSizeIterator for Iter<'_> {}

impl<'a> IntoIterator for &'a PriceTable {
    type Item = PriceRef<'a>;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl std::fmt::Debug for PriceTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for PriceTable {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.len() == other.len()
                && self.iter().zip(other.iter()).all(|(a, b)| {
                    a.date() == b.date()
                        && a.commodity() == b.commodity()
                        && a.target() == b.target()
                        && a.quantity().mantissa == b.quantity().mantissa
                        && a.quantity().places == b.quantity().places
                        && a.style() == b.style()
                        && a.source_file() == b.source_file()
                }))
    }
}

impl Eq for PriceTable {}

impl From<&[PriceDirective]> for PriceTable {
    fn from(directives: &[PriceDirective]) -> Self {
        directives.iter().collect()
    }
}

impl From<Vec<PriceDirective>> for PriceTable {
    fn from(directives: Vec<PriceDirective>) -> Self {
        directives.iter().collect()
    }
}

impl<'a> FromIterator<&'a PriceDirective> for PriceTable {
    fn from_iter<I: IntoIterator<Item = &'a PriceDirective>>(iter: I) -> Self {
        let mut builder = PriceTableBuilder::default();
        for directive in iter {
            builder.push_directive(directive);
        }
        builder.finish()
    }
}

impl FromIterator<PriceDirective> for PriceTable {
    fn from_iter<I: IntoIterator<Item = PriceDirective>>(iter: I) -> Self {
        let mut builder = PriceTableBuilder::default();
        for directive in iter {
            builder.push_directive(&directive);
        }
        builder.finish()
    }
}

impl<'a> FromIterator<PriceRef<'a>> for PriceTable {
    fn from_iter<I: IntoIterator<Item = PriceRef<'a>>>(iter: I) -> Self {
        let mut builder = PriceTableBuilder::default();
        for price in iter {
            builder.push_parts(
                price.date(),
                &price.commodity().0,
                &price.target().0,
                price.quantity(),
                price.style(),
                price.source_file(),
            );
        }
        builder.finish()
    }
}

pub use crate::reports::prices::PriceSet;

/// Accumulates prices in declaration order, then [`PriceTableBuilder::finish`]es
/// them into a [`PriceTable`]. The parser pushes straight into one, so a
/// [`PriceDirective`] per line never exists.
#[derive(Default)]
pub struct PriceTableBuilder {
    commodity_ids: HashMap<String, u32>,
    commodities: Vec<String>,
    date_ids: HashMap<String, u32>,
    dates: Vec<String>,
    style_ids: HashMap<StyleEntry, u32>,
    styles: Vec<StyleEntry>,
    /// The last style pushed, so a run of same-styled prices skips the hash.
    last_style: Option<u32>,
    files: Vec<PathBuf>,
    big: Vec<Dec>,
    raw: Vec<RawRow>,
    /// The last date and target interned: both arrive in long runs.
    last_date: Option<u32>,
    last_to: Option<u32>,
    /// Per raw `from` id, its `(to, pair id)`s: few targets each, so a scan
    /// beats hashing.
    pair_ids: Vec<Vec<(u32, u32)>>,
    /// Per pair id, its raw `(from, to)` and row count.
    raw_pairs: Vec<(u32, u32)>,
    pair_counts: Vec<usize>,
}

/// A row before ids are remapped to sorted order.
#[derive(Clone, Copy)]
struct RawRow {
    pair: u32,
    date: u32,
    style: u32,
    file: u32,
    mantissa: i64,
}

impl PriceTableBuilder {
    /// How many prices have been pushed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.raw.len()
    }

    /// Whether nothing has been pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    /// Append one price: `commodity` priced at `price` on `date` (`YYYY-MM-DD`),
    /// declared in `source_file`.
    pub fn push(&mut self, date: &str, commodity: &str, price: &Amount, source_file: &Path) {
        self.push_parts(
            date,
            commodity,
            &price.commodity.0,
            price.quantity,
            &price.style,
            source_file,
        );
    }

    /// Append an owned directive.
    pub fn push_directive(&mut self, directive: &PriceDirective) {
        self.push(
            &directive.date,
            &directive.commodity.0,
            &directive.price,
            &directive.source_file,
        );
    }

    /// Append every price of `table`, in its declaration order.
    pub fn extend_from_table(&mut self, table: &PriceTable) {
        for price in table.iter() {
            self.push_parts(
                price.date(),
                &price.commodity().0,
                &price.target().0,
                price.quantity(),
                price.style(),
                price.source_file(),
            );
        }
    }

    fn push_parts(
        &mut self,
        date: &str,
        from: &str,
        to: &str,
        quantity: Dec,
        style: &AmountStyle,
        source_file: &Path,
    ) {
        let from = intern(&mut self.commodity_ids, &mut self.commodities, from);
        let to = intern_run(
            &mut self.commodity_ids,
            &mut self.commodities,
            &mut self.last_to,
            to,
        );
        let date = intern_run(
            &mut self.date_ids,
            &mut self.dates,
            &mut self.last_date,
            date,
        );
        let pair = self.pair_id(from, to);
        let style_id = self.style_id(style, quantity.places, to);
        let file = match self.files.last() {
            Some(last) if last == source_file => self.files.len() - 1,
            _ => self
                .files
                .iter()
                .rposition(|file| file == source_file)
                .unwrap_or_else(|| {
                    self.files.push(source_file.to_path_buf());
                    self.files.len() - 1
                }),
        };
        let (style, mantissa) = match i64::try_from(quantity.mantissa) {
            Ok(mantissa) => (style_id, mantissa),
            Err(_) => {
                self.big.push(quantity);
                (
                    style_id | BIG,
                    i64::try_from(self.big.len() - 1).unwrap_or(i64::MAX),
                )
            }
        };
        self.raw.push(RawRow {
            pair,
            date,
            style,
            file: u32::try_from(file).unwrap_or(u32::MAX),
            mantissa,
        });
    }

    fn pair_id(&mut self, from: u32, to: u32) -> u32 {
        let from_index = from as usize;
        if self.pair_ids.len() <= from_index {
            self.pair_ids.resize_with(from_index + 1, Vec::new);
        }
        let pair = match self.pair_ids[from_index]
            .iter()
            .find(|(target, _)| *target == to)
        {
            Some(&(_, pair)) => pair,
            None => {
                let pair = u32::try_from(self.raw_pairs.len()).unwrap_or(u32::MAX);
                self.pair_ids[from_index].push((to, pair));
                self.raw_pairs.push((from, to));
                self.pair_counts.push(0);
                pair
            }
        };
        self.pair_counts[pair as usize] += 1;
        pair
    }

    fn style_id(&mut self, style: &AmountStyle, places: u32, target: u32) -> u32 {
        if let Some(last) = self.last_style {
            let seen = &self.styles[last as usize];
            if seen.places == places && seen.target == target && seen.style == *style {
                return last;
            }
        }
        let entry = StyleEntry {
            style: style.clone(),
            places,
            target,
        };
        let id = *self.style_ids.entry(entry.clone()).or_insert_with(|| {
            self.styles.push(entry);
            u32::try_from(self.styles.len() - 1).unwrap_or(u32::MAX)
        });
        self.last_style = Some(id);
        id
    }

    /// Sort, index and freeze the table.
    #[must_use]
    pub fn finish(self) -> PriceTable {
        let (commodities, commodity_remap) = sorted_with_remap(self.commodities);
        let (dates, date_remap) = sorted_with_remap(self.dates);
        // Pairs in (from, to) order, each with its slice of the rows.
        let mut pair_order: Vec<usize> = (0..self.raw_pairs.len()).collect();
        let sorted_pair = |pair: usize| {
            let (from, to) = self.raw_pairs[pair];
            (commodity_remap[from as usize], commodity_remap[to as usize])
        };
        pair_order.sort_unstable_by_key(|&pair| sorted_pair(pair));
        let mut pairs: Vec<Pair> = Vec::with_capacity(pair_order.len());
        let mut cursor = vec![0usize; self.raw_pairs.len()];
        let mut start = 0;
        for &pair in &pair_order {
            let (from, to) = sorted_pair(pair);
            let end = start + self.pair_counts[pair];
            pairs.push(Pair {
                from,
                to,
                start,
                end,
            });
            cursor[pair] = start;
            start = end;
        }

        // A stable counting sort into each pair's slice keeps declaration
        // order within it; a pair whose dates then aren't ascending (an
        // out-of-order file) gets a stable sort by date.
        let mut rows = vec![
            Row {
                date: 0,
                seq: 0,
                style: 0,
                file: 0,
                mantissa: 0,
            };
            self.raw.len()
        ];
        for (seq, raw) in self.raw.into_iter().enumerate() {
            let slot = &mut cursor[raw.pair as usize];
            rows[*slot] = Row {
                date: date_remap[raw.date as usize],
                seq: u32::try_from(seq).unwrap_or(u32::MAX),
                style: raw.style,
                file: raw.file,
                mantissa: raw.mantissa,
            };
            *slot += 1;
        }
        for pair in &pairs {
            let slice = &mut rows[pair.start..pair.end];
            if !slice.is_sorted_by_key(|row| row.date) {
                slice.sort_by_key(|row| row.date);
            }
        }

        let count = commodities.len();
        let by_from = csr_offsets(count, pairs.iter().map(|pair| pair.from as usize));
        let by_to = csr_offsets(count, pairs.iter().map(|pair| pair.to as usize));
        // Pairs are sorted by (from, to), so a stable sort by `to` leaves each
        // `to` group ascending by `from`.
        let mut to_pairs: Vec<usize> = (0..pairs.len()).collect();
        to_pairs.sort_by_key(|&pair| pairs[pair].to);

        let styles = self
            .styles
            .into_iter()
            .map(|entry| StyleEntry {
                target: commodity_remap[entry.target as usize],
                ..entry
            })
            .collect();
        PriceTable(Arc::new(Inner {
            commodities: commodities.into_iter().map(Commodity).collect(),
            dates,
            styles,
            files: self.files,
            big: self.big,
            rows,
            pairs,
            by_from,
            by_to,
            to_pairs,
            declared: OnceLock::new(),
            alias_rates: Arc::default(),
        }))
    }
}

/// The id of `value`, adding it if new.
fn intern(ids: &mut HashMap<String, u32>, values: &mut Vec<String>, value: &str) -> u32 {
    if let Some(&id) = ids.get(value) {
        return id;
    }
    let id = u32::try_from(values.len()).unwrap_or(u32::MAX);
    values.push(value.to_string());
    ids.insert(value.to_string(), id);
    id
}

/// [`intern`], trying the previous id first.
fn intern_run(
    ids: &mut HashMap<String, u32>,
    values: &mut Vec<String>,
    last: &mut Option<u32>,
    value: &str,
) -> u32 {
    if let Some(id) = *last
        && values[id as usize] == value
    {
        return id;
    }
    let id = intern(ids, values, value);
    *last = Some(id);
    id
}

/// `values` sorted, plus each original position's new id.
fn sorted_with_remap(values: Vec<String>) -> (Vec<String>, Vec<u32>) {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_unstable_by(|&a, &b| values[a].cmp(&values[b]));
    let mut remap = vec![0u32; values.len()];
    for (new, &old) in order.iter().enumerate() {
        remap[old] = u32::try_from(new).unwrap_or(u32::MAX);
    }
    let mut slots: Vec<Option<String>> = values.into_iter().map(Some).collect();
    let sorted = order
        .iter()
        .map(|&old| slots[old].take().unwrap_or_default())
        .collect();
    (sorted, remap)
}

/// CSR offsets for `count` buckets from each item's bucket (items may come in
/// any order; only the counts matter).
fn csr_offsets(count: usize, buckets: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut offsets = vec![0usize; count + 1];
    for bucket in buckets {
        offsets[bucket + 1] += 1;
    }
    for index in 0..count {
        offsets[index + 1] += offsets[index];
    }
    offsets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CommoditySide;

    fn style(precision: u32) -> AmountStyle {
        AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision,
        }
    }

    fn directive(date: &str, from: &str, mantissa: i128, places: u32, to: &str) -> PriceDirective {
        PriceDirective {
            date: date.to_string(),
            commodity: Commodity(from.to_string()),
            price: Amount {
                commodity: Commodity(to.to_string()),
                quantity: Dec::new(mantissa, places),
                style: style(places),
                cost: None,
                lot: None,
                commodity_as_written: None,
            },
            source_file: PathBuf::from(format!("/j/{from}.journal")),
        }
    }

    fn sample() -> Vec<PriceDirective> {
        vec![
            directive("2025-01-02", "VTI", 25012, 2, "$"),
            directive("2025-01-01", "EUR", 110, 2, "$"),
            directive("2025-01-01", "VTI", 24900, 2, "$"),
            directive("2025-01-02", "EUR", 95, 2, "GBP"),
            directive("2025-01-02", "EUR", 111, 2, "$"),
            directive("2025-01-02", "BIG", i128::from(i64::MAX) * 10, 0, "$"),
        ]
    }

    #[test]
    fn iteration_round_trips_declaration_order() {
        let table = PriceTable::from(sample());
        assert_eq!(table.to_directives(), sample());
        assert_eq!(table.len(), 6);
        assert_eq!(
            table.get(3).map(|p| p.to_directive()),
            Some(sample()[3].clone())
        );
    }

    #[test]
    fn pairs_are_ordered_like_the_price_graph() {
        let table = PriceTable::from(sample());
        let names: Vec<(String, String, usize)> = table
            .pairs()
            .iter()
            .map(|pair| {
                (
                    table.commodity(pair.from).0.clone(),
                    table.commodity(pair.to).0.clone(),
                    table.rows(pair).len(),
                )
            })
            .collect();
        let expected = [
            ("BIG", "$", 1),
            ("EUR", "$", 2),
            ("EUR", "GBP", 1),
            ("VTI", "$", 2),
        ]
        .map(|(a, b, n)| (a.to_string(), b.to_string(), n));
        assert_eq!(names, expected);
        let dollar = table
            .commodity_id(&Commodity("$".into()))
            .expect("priced in $");
        let into: Vec<&str> = table
            .pairs_to(dollar)
            .map(|pair| table.commodity(pair.from).0.as_str())
            .collect();
        assert_eq!(into, ["BIG", "EUR", "VTI"]);
    }

    #[test]
    fn a_pairs_rows_ascend_by_date() {
        let table = PriceTable::from(sample());
        let vti = table.commodity_id(&Commodity("VTI".into())).expect("VTI");
        let pair = table.pairs_from(vti)[0];
        let dates: Vec<&str> = table
            .rows(&pair)
            .iter()
            .map(|row| table.view(&pair, row).date())
            .collect();
        assert_eq!(dates, ["2025-01-01", "2025-01-02"]);
        assert_eq!(table.dates_through("2025-01-01"), 1);
        assert_eq!(table.dates_before("2025-01-01"), 0);
    }

    #[test]
    fn a_row_is_24_bytes() {
        assert_eq!(std::mem::size_of::<Row>(), 24);
    }
}
