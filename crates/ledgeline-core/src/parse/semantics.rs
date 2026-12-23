//! hledger 2's journal-wide commodity semantics, applied once the whole file
//! tree has been read. Each fact below was verified against
//! hledger 2.0 with `print -O json` on invented journals, 2026-12-04.
//!
//! # Declarations merge
//!
//! A commodity declared more than once (in one file, in an `include`, …) is
//! one commodity: a later declaration's display style, if it has one,
//! replaces the earlier style; its tags take precedence over the earlier tags
//! (both stay queryable, the later first); and its `alias:` tags add to the
//! earlier ones. hledger 1.52 replaced the whole declaration, so a later
//! symbol-only `commodity EUR ; note: x` wiped an earlier style.
//! [`merge_declarations`] leaves one entry per commodity in
//! [`Journal::commodity_styles`] and [`Journal::commodity_tags`].
//!
//! # A declared style is journal-wide
//!
//! The declared style styles every amount of that commodity, those written
//! before the directive included (hledger 1.52 too): its symbol side and
//! spacing, decimal mark and digit groups, with each amount's precision as
//! written. Only the decimal mark used to READ a number is positional, and
//! the parser has already used it. [`apply_styles`].
//!
//! # An undeclared commodity has one style too
//!
//! A commodity no directive styles gets one display style, settled from its
//! amounts the way hledger's `canonicalStyle` settles it, and that styles
//! every amount of it like a declared style would ([`settled_styles`],
//! [`settle_style`]). `EUR10.00` then `1.000,00 EUR` show as `EUR10,00` and
//! `EUR1.000,00`. Verified with hledger 2.0.99 (and 1.52) `print -O json`
//! on invented journals, 2026-12-19:
//!
//! - The amounts that count, in this order: `P` directive amounts, then every
//!   posting amount in file order, an inferred one included. Costs, lot costs
//!   and balance assertions are styled but do not count (`5 EUR`, `-5 EUR`
//!   and `@ 1.000,50 EUR` show the cost as `@ 1000.50 EUR`).
//! - The symbol's side and spacing are the first amount's.
//! - The digit groups (mark and sizes) are the first ones written.
//! - The decimal mark is the one those groups imply (`,` beside `.` groups,
//!   else `.`); with no groups, the first decimal mark written, else `.`.
//! - Only a written mark counts. `decimal-mark ,` says how to read numbers,
//!   so under it `2 AAA` and `-2 AAA` settle to a `.` mark, while `3,5 BBB`
//!   keeps its `,`.
//! - A commodity with only one amount keeps that amount's style as written,
//!   so `-1712 D` has no decimal mark at all (JSON `asdecimalmark: null`).
//! - Each amount keeps its own precision (`print` does not round).
//! - hledger settles the styles once more after balancing, so the amount a
//!   balance assignment posts and the leg inferred beside it count, and so
//!   do the legs lot tracking infers (the `-2 AAA` an equity leg takes
//!   opposite `2 AAA {1.500 EUR}`), but not the gain posting it adds
//!   ([`settle_again`], [`settle_after_lots`]).
//!
//! hledger reads each `-f` file on its own and the first file's style wins
//! for every file; Ledgeline reads one file tree, whose `include`s settle one
//! style together, as hledger's do.
//!
//! # Commodity aliases canonicalise
//!
//! `commodity USD 1.00 ; alias: $, alias: US$` makes `$5` and `US$5` read as
//! `USD 5` everywhere in the file tree, before or after the directive: posting
//! amounts, costs, lot costs, balance assertions, `P` directives, periodic
//! and auto-posting rules. So `$100` and `-100 USD` balance, and an elided
//! leg is inferred in USD. [`canonicalise`].
//!
//! - A **plain** alias keeps the amount's quantity and written precision and
//!   takes the canonical commodity's style: its declared style, or else the
//!   style of the first amount written in the canonical symbol itself.
//! - A **unit** alias (`commodity 1.00 hrs ; alias: 60 min`) divides the
//!   quantity: `30 min` is `0.5 hrs`, shown at the canonical commodity's
//!   declared precision (2 here). A conversion that does not terminate is kept
//!   at [`UNIT_PLACES`] places and shown at eight, as hledger 2's JSON reports
//!   it (hledger keeps 255 places internally; see the build log). A unit cost
//!   scales with the quantity (`30 min @ $1` is `0.5 hrs @ $60`), or becomes
//!   the exact total cost when the conversion repeats (`10 min @ $1` is
//!   `0.16666667 hrs @@ $10`); a total cost is unchanged.
//!
//! `print` (text) would show amounts as written; `print -O json`, the wire
//! Ledgeline serves, shows them canonical, and so does the model.
// MERGE SEAM: a re-rendered posting writes the canonical symbol
// (`USD 5`), not the alias it was written with (`$5`). hledger 2 reads both
// the same; hledger 1.x does not. The writer would need the written symbol,
// which the model does not keep.

use super::ParseError;
use crate::decimal::Dec;
use crate::model::{
    Amount, AmountStyle, AutoAmount, Commodity, CommodityAlias, CostKind, DigitGroups, Journal,
    Posting, WrittenCommodity,
};
use crate::price_table::{AliasRate, PriceTable};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The places a non-terminating unit-alias conversion is kept at (hledger
/// 2's JSON reports such a quantity at ten).
pub(crate) const UNIT_PLACES: u32 = 10;

/// The display precision hledger 2 gives a non-terminating conversion.
const REPEATING_PRECISION: u32 = 8;

/// Apply every journal-wide commodity rule to a freshly parsed journal.
/// `declared` holds every commodity whose amounts were read with a declared
/// style (the journal's own, or one lent by the journal it is read beside);
/// the rest get the style hledger settles from their amounts.
///
/// # Errors
/// [`ParseError`] on decimal overflow while converting or re-inferring.
pub(super) fn finish(
    journal: &mut Journal,
    declared: &HashSet<Commodity>,
) -> Result<(), ParseError> {
    merge_declarations(journal);
    canonicalise(journal)?;
    apply_styles(journal, declared);
    Ok(())
}

/// Settle each undeclared commodity's style again, as hledger does once it
/// has balanced the journal: amounts inferred since [`finish`] (a balance
/// assignment's, and the leg inferred beside it) count as amounts of their
/// commodity too. `declared` as for [`finish`].
pub(super) fn settle_again(journal: &mut Journal, declared: &HashSet<Commodity>) {
    apply_styles(journal, declared);
}

/// [`settle_again`] once lot tracking has balanced the journal the hledger 2
/// way: an amount it infers (the `-2 AAA` an equity leg takes, where the
/// parser inferred a cost) counts as one more amount of its commodity, and a
/// cost it adds takes its commodity's style. A style lent by another journal
/// is not known here and settles like an undeclared one; its amounts all
/// share it, so it settles to itself.
///
/// This only adds to what [`finish`] counted: a leg the parser inferred at
/// cost (`-$275` opposite `5 AAPL {$55}`) has already counted towards its
/// commodity, though lot tracking replaces it and hledger never sees it.
/// Such a commodity can show a `.` mark where hledger leaves it unset, which
/// it shows as `.` too.
pub(crate) fn settle_after_lots(journal: &mut Journal) {
    let declared: HashSet<Commodity> = journal
        .commodity_styles
        .iter()
        .map(|(commodity, _)| commodity.clone())
        .collect();
    settle_again(journal, &declared);
}

/// One entry per commodity in `commodity_styles` (the last declared style, at
/// the first declaration's position) and in `commodity_tags` (every
/// declaration's tags, the latest declaration's first).
fn merge_declarations(journal: &mut Journal) {
    let mut styles: Vec<(Commodity, AmountStyle)> = Vec::new();
    let mut at: HashMap<Commodity, usize> = HashMap::new();
    for (commodity, style) in std::mem::take(&mut journal.commodity_styles) {
        match at.get(&commodity) {
            Some(&index) => styles[index].1 = style,
            None => {
                at.insert(commodity.clone(), styles.len());
                styles.push((commodity, style));
            }
        }
    }
    journal.commodity_styles = styles;

    let mut tags: Vec<(Commodity, Vec<(String, String)>)> = Vec::new();
    let mut at: HashMap<Commodity, usize> = HashMap::new();
    for (commodity, declared) in std::mem::take(&mut journal.commodity_tags) {
        match at.get(&commodity) {
            Some(&index) => {
                let earlier = std::mem::replace(&mut tags[index].1, declared);
                tags[index].1.extend(earlier);
            }
            None => {
                at.insert(commodity.clone(), tags.len());
                tags.push((commodity, declared));
            }
        }
    }
    journal.commodity_tags = tags;
}

/// What an alias symbol stands for.
struct Target {
    canonical: Commodity,
    /// Alias units per canonical unit, for a unit alias.
    per_unit: Option<Dec>,
}

/// The usable aliases, by symbol, accepted in declaration order:
/// [`alias_problem`] has already reported (at its line) every alias hledger 2
/// would refuse, and those are the ones left out here — a symbol already
/// aliased, an alias that names an accepted alias's commodity, or one declared
/// on a commodity that is itself an alias.
fn alias_table(aliases: &[CommodityAlias]) -> HashMap<String, Target> {
    let mut table: HashMap<String, Target> = HashMap::new();
    for alias in aliases {
        let refused = table.contains_key(&alias.symbol)
            || table.contains_key(&alias.commodity.0)
            || table
                .values()
                .any(|target| target.canonical.0 == alias.symbol)
            || alias.symbol == alias.commodity.0
            || alias.quantity.is_some_and(|quantity| quantity.is_zero());
        if !refused {
            table.insert(
                alias.symbol.clone(),
                Target {
                    canonical: alias.commodity.clone(),
                    per_unit: alias.quantity,
                },
            );
        }
    }
    table
}

/// The unit aliases hledger 2 accepts (the ones the parser applies), each as
/// its canonical commodity, the alias symbol, and alias units per canonical
/// unit (`TOK`, `kTOK`, `0.001` for `commodity TOK ; alias: 1e-3 kTOK`),
/// sorted. A plain alias (no quantity) is only another spelling and is left out.
pub(crate) fn unit_alias_rates(aliases: &[CommodityAlias]) -> Vec<(Commodity, String, Dec)> {
    let mut rates: Vec<(Commodity, String, Dec)> = alias_table(aliases)
        .into_iter()
        .filter_map(|(symbol, target)| target.per_unit.map(|rate| (target.canonical, symbol, rate)))
        .collect();
    rates.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rates
}

/// Why hledger 2 refuses `alias`, declared on `commodity`, given the aliases
/// declared before it; `None` when it is fine. Checked while parsing, where
/// the line is known.
pub(super) fn alias_problem(earlier: &[CommodityAlias], alias: &CommodityAlias) -> Option<String> {
    if let Some(other) = earlier
        .iter()
        .find(|seen| seen.symbol == alias.symbol && seen.commodity != alias.commodity)
    {
        return Some(format!(
            "Alias '{}' is declared on more than one commodity (hledger 2 refuses this). \
             Ledgeline reads it as {}, where it was declared first",
            alias.symbol, other.commodity.0
        ));
    }
    let aliased = if earlier.iter().any(|seen| seen.symbol == alias.commodity.0) {
        Some(&alias.commodity.0)
    } else {
        earlier
            .iter()
            .any(|seen| seen.commodity.0 == alias.symbol)
            .then_some(&alias.symbol)
    };
    if let Some(symbol) = aliased {
        return Some(format!(
            "Commodity '{symbol}' has aliases, but is also an alias of another commodity \
             (hledger 2 refuses this). Ledgeline ignores the alias {}",
            alias.symbol
        ));
    }
    alias
        .quantity
        .is_some_and(|quantity| quantity.is_zero())
        .then(|| {
            format!(
                "commodity alias {}: the unit quantity can't be zero",
                alias.symbol
            )
        })
}

/// Convert every amount written with an alias to its canonical commodity,
/// then re-infer the elided leg of each entry that held one.
fn canonicalise(journal: &mut Journal) -> Result<(), ParseError> {
    let table = alias_table(&journal.commodity_aliases);
    if table.is_empty() {
        return Ok(());
    }
    let declared: HashMap<Commodity, AmountStyle> =
        journal.commodity_styles.iter().cloned().collect();
    // The style an undeclared canonical commodity's converted amounts take:
    // that of the first amount written in its own symbol.
    let mut seen: HashMap<Commodity, AmountStyle> = HashMap::new();
    visit_amounts(journal, &mut |amount| {
        seen.entry(amount.commodity.clone())
            .or_insert_with(|| amount.style.clone());
        Ok(())
    })?;
    // `visit_amounts` leaves the `P` prices out; they come last, as before.
    for price in &journal.prices {
        seen.entry(price.target().clone())
            .or_insert_with(|| price.style().clone());
    }
    let convert = |amount: &mut Amount| -> Result<bool, ParseError> {
        convert_amount(amount, &table, &declared, &seen)
    };
    for transaction in &mut journal.transactions {
        if convert_postings(&mut transaction.postings, &convert)? {
            reinfer(&mut transaction.postings)?;
        }
    }
    for periodic in &mut journal.periodic_transactions {
        if convert_postings(&mut periodic.postings, &convert)? {
            reinfer(&mut periodic.postings)?;
        }
    }
    for rule in &mut journal.auto_rules {
        for posting in &mut rule.postings {
            match &mut posting.amount {
                AutoAmount::Fixed(amount) => {
                    convert(amount)?;
                }
                AutoAmount::Scale {
                    commodity: Some(template),
                    ..
                } => {
                    convert(template)?;
                }
                AutoAmount::Scale {
                    commodity: None, ..
                }
                | AutoAmount::Inferred => {}
            }
            if let Some(assertion) = &mut posting.balance_assertion {
                convert(&mut assertion.amount)?;
            }
        }
    }
    journal.prices = journal.prices.try_map(|price| {
        convert(&mut price.price)?;
        if let Some(target) = table.get(&price.commodity.0) {
            // One alias unit costs the price, so one canonical unit costs
            // `per_unit` times it.
            if let Some(per_unit) = target.per_unit {
                price.price.quantity = price.price.quantity.mul(per_unit)?;
            }
            price.commodity = target.canonical.clone();
        }
        Ok::<(), ParseError>(())
    })?;
    // The accepted aliases are also fixed exchange rates for valuation.
    let mut rates: Vec<AliasRate> = table
        .iter()
        .map(|(symbol, target)| AliasRate {
            canonical: target.canonical.clone(),
            alias: Commodity(symbol.clone()),
            per_canonical: target.per_unit.unwrap_or(Dec::new(1, 0)),
        })
        .collect();
    rates.sort_by(|a, b| (&a.canonical, &a.alias).cmp(&(&b.canonical, &b.alias)));
    journal.prices = std::mem::take(&mut journal.prices).with_alias_rates(rates);
    Ok(())
}

/// Convert each posting's amounts and assertion; whether any changed.
fn convert_postings(
    postings: &mut [Posting],
    convert: &dyn Fn(&mut Amount) -> Result<bool, ParseError>,
) -> Result<bool, ParseError> {
    let mut changed = false;
    for posting in postings {
        for amount in &mut posting.amounts {
            changed |= convert(amount)?;
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            changed |= convert(&mut assertion.amount)?;
        }
    }
    Ok(changed)
}

/// Convert `amount` (its cost and lot cost too) if it is written with an
/// alias; whether anything changed.
fn convert_amount(
    amount: &mut Amount,
    table: &HashMap<String, Target>,
    declared: &HashMap<Commodity, AmountStyle>,
    seen: &HashMap<Commodity, AmountStyle>,
) -> Result<bool, ParseError> {
    let mut changed = false;
    if let Some(cost) = amount.cost.as_deref_mut() {
        changed |= convert_bare(&mut cost.amount, table, declared, seen)?.is_some();
    }
    if let Some(lot) = amount.lot.as_deref_mut()
        && let Some(lot_cost) = lot.cost.as_mut()
    {
        changed |= convert_bare(&mut lot_cost.amount, table, declared, seen)?.is_some();
        changed |= convert_bare(&mut lot_cost.basis, table, declared, seen)?.is_some();
    }
    let written = amount.quantity;
    let Some((per_unit, exact)) = convert_bare(amount, table, declared, seen)? else {
        return Ok(changed);
    };
    // A cost per ALIAS unit is a cost per `1 / per_unit` canonical units.
    if let Some(per_unit) = per_unit {
        if let Some(cost) = amount.cost.as_deref_mut()
            && cost.kind == CostKind::Unit
        {
            if exact {
                cost.amount.quantity = cost.amount.quantity.mul(per_unit)?;
            } else {
                // The exact total (the written alias units times their unit
                // cost) instead of a unit cost that would not be exact.
                cost.amount.quantity = written.abs()?.mul(cost.amount.quantity)?.normalized();
                cost.kind = CostKind::Total;
            }
        }
        if let Some(lot_cost) = amount.lot.as_deref_mut().and_then(|lot| lot.cost.as_mut()) {
            lot_cost.basis.quantity = lot_cost.basis.quantity.mul(per_unit)?;
            if lot_cost.kind == CostKind::Unit {
                lot_cost.amount.quantity = lot_cost.amount.quantity.mul(per_unit)?;
            }
        }
    }
    Ok(true)
}

/// Convert just `amount`'s own commodity and quantity, returning the unit
/// size it was converted by (`None` for a plain alias) and whether the
/// conversion was exact; `None` when it is not written with an alias.
fn convert_bare(
    amount: &mut Amount,
    table: &HashMap<String, Target>,
    declared: &HashMap<Commodity, AmountStyle>,
    seen: &HashMap<Commodity, AmountStyle>,
) -> Result<Option<(Option<Dec>, bool)>, ParseError> {
    let Some(target) = table.get(&amount.commodity.0) else {
        return Ok(None);
    };
    let canonical_style = declared
        .get(&target.canonical)
        .or_else(|| seen.get(&target.canonical));
    let (quantity, precision, exact) = match target.per_unit {
        None => (amount.quantity, amount.style.precision, true),
        Some(per_unit) => {
            let (quantity, exact) = amount.quantity.div(per_unit, UNIT_PLACES)?;
            let precision = if exact {
                // The canonical commodity's display precision, never fewer
                // places than the result has.
                canonical_style
                    .map_or(amount.style.precision, |style| style.precision)
                    .max(quantity.places)
            } else {
                REPEATING_PRECISION
            };
            (quantity, precision, exact)
        }
    };
    if target.per_unit.is_none() {
        // A plain alias changes only the spelling, so a writer can put it back.
        amount.commodity_as_written = Some(Box::new(WrittenCommodity {
            symbol: amount.commodity.clone(),
            style: amount.style.clone(),
        }));
    }
    amount.commodity = target.canonical.clone();
    amount.quantity = quantity;
    if let Some(style) = canonical_style {
        amount.style = AmountStyle {
            precision,
            ..style.clone()
        };
    } else {
        amount.style.precision = precision;
    }
    Ok(Some((target.per_unit, exact)))
}

/// Re-infer the elided posting of each balancing group from the others, as
/// the parser inferred it before the amounts were converted.
///
/// Not in an entry holding a balance assignment: its elided legs wait for
/// the running balance ([`crate::assignments`]), which reads the converted
/// amounts.
fn reinfer(postings: &mut [Posting]) -> Result<(), ParseError> {
    if postings.iter().any(Posting::is_balance_assignment) {
        return Ok(());
    }
    super::infer_elided(postings, |posting| posting.elided)
}

/// Style every amount of a commodity with its one display style, keeping each
/// amount's own precision: the (merged) declared style, else the style
/// settled from the commodity's amounts ([`settled_styles`]). A commodity in
/// `declared` that the journal does not declare itself was read with a style
/// lent from outside, and keeps it.
fn apply_styles(journal: &mut Journal, declared: &HashSet<Commodity>) {
    let mut styles = settled_styles(journal, declared);
    styles.extend(journal.commodity_styles.iter().cloned());
    if styles.is_empty() {
        return;
    }
    let _ = visit_amounts(journal, &mut |amount| {
        if let Some(style) = styles.get(&amount.commodity) {
            amount.style = AmountStyle {
                precision: amount.style.precision,
                ..style.clone()
            };
        }
        Ok(())
    });
    journal.prices.restyle(|commodity, style| {
        styles.get(commodity).map(|settled| AmountStyle {
            precision: style.precision,
            ..settled.clone()
        })
    });
}

/// The display style of each commodity outside `declared`, settled from its
/// amounts in hledger's order: `P` directive amounts in declaration order,
/// then every written posting amount in file order. A commodity only costs,
/// lot costs or balance assertions mention has none, and those amounts keep
/// their own styles, as in hledger.
///
/// An inferred posting amount counts as one more amount of its commodity
/// (so `10 X` with an inferred `-10 X` shows with `.`), but lends no format
/// to a commodity some written amount gives one: hledger styles the written
/// amounts before it balances an entry, so an inferred amount already has
/// their style, while here it has the style of the amount it was inferred
/// from, which may be a cost (`$5 @@ 4 EUR` with an amountless leg, then
/// `EUR 5,00`: the leg is `EUR -4`). For a commodity only inferred amounts
/// show, their styles settle it.
///
/// Periodic (`~`) rule amounts settle only a commodity nothing above does,
/// after the inferred amounts: hledger counts them once `--forecast` turns
/// them into entries, and a projection file may hold nothing else.
fn settled_styles(
    journal: &Journal,
    declared: &HashSet<Commodity>,
) -> HashMap<Commodity, AmountStyle> {
    let undeclared = |amount: &&Amount| !declared.contains(&amount.commodity);
    let postings = || {
        journal
            .transactions
            .iter()
            .flat_map(|transaction| &transaction.postings)
            // A posting lot tracking generates (a gain) is added after
            // hledger settles its styles.
            .filter(|posting| posting.generated.is_none())
            .flat_map(|posting| {
                posting
                    .amounts
                    .iter()
                    .map(|amount| (posting.elided, amount))
            })
            .filter(|(_, amount)| undeclared(amount))
    };
    // One entry per distinct price style; how many prices share it is
    // counted below, only where it decides anything.
    let written = journal
        .prices
        .target_styles()
        .filter(|(commodity, _)| !declared.contains(*commodity))
        .chain(
            postings()
                .filter(|(inferred, _)| !inferred)
                .map(|(_, amount)| (&amount.commodity, &amount.style)),
        );
    let mut settling = gather(written);
    let mut fallback: HashMap<&Commodity, Settling> = HashMap::new();
    for (_, amount) in postings().filter(|(inferred, _)| *inferred) {
        match settling.get_mut(&amount.commodity) {
            Some(written) => written.several = true,
            None => add(&mut fallback, &amount.commodity, &amount.style),
        }
    }
    let periodic = journal
        .periodic_transactions
        .iter()
        .flat_map(|periodic| &periodic.postings)
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| undeclared(amount) && !settling.contains_key(&amount.commodity));
    for amount in periodic {
        add(&mut fallback, &amount.commodity, &amount.style);
    }
    settling.extend(fallback);
    settling
        .into_iter()
        .map(|(commodity, mut settling)| {
            // A lone price style may be shared by several prices.
            settling.several |= quoted_in(&journal.prices, commodity) > 1;
            (commodity.clone(), settle_style(settling))
        })
        .collect()
}

/// Each commodity's [`Settling`] over `amounts`, in their order.
fn gather<'a>(
    amounts: impl IntoIterator<Item = (&'a Commodity, &'a AmountStyle)>,
) -> HashMap<&'a Commodity, Settling> {
    let mut settling = HashMap::new();
    for (commodity, style) in amounts {
        add(&mut settling, commodity, style);
    }
    settling
}

/// Fold one more amount of `commodity` into `settling`.
fn add<'a>(
    settling: &mut HashMap<&'a Commodity, Settling>,
    commodity: &'a Commodity,
    style: &AmountStyle,
) {
    match settling.entry(commodity) {
        Entry::Occupied(mut entry) => entry.get_mut().add(style),
        Entry::Vacant(entry) => {
            entry.insert(Settling::new(style));
        }
    }
}

/// How many `P` directive amounts are in `commodity`.
fn quoted_in(prices: &PriceTable, commodity: &Commodity) -> usize {
    prices.commodity_id(commodity).map_or(0, |id| {
        prices
            .pairs_to(id)
            .map(|pair| prices.rows(pair).len())
            .sum()
    })
}

/// What [`settle_style`] needs to know about a commodity's amounts, gathered
/// in order.
struct Settling {
    /// The first amount's style.
    first: AmountStyle,
    /// The first digit groups written.
    groups: Option<Arc<DigitGroups>>,
    /// The first decimal mark written.
    mark: Option<char>,
    /// Whether there was more than one amount.
    several: bool,
}

impl Settling {
    fn new(style: &AmountStyle) -> Self {
        Self {
            first: style.clone(),
            groups: style.digit_groups.clone(),
            mark: style.decimal_mark,
            several: false,
        }
    }

    fn add(&mut self, style: &AmountStyle) {
        self.several = true;
        if self.groups.is_none() {
            self.groups.clone_from(&style.digit_groups);
        }
        self.mark = self.mark.or(style.decimal_mark);
    }
}

/// hledger's `canonicalStyle` folded over a commodity's amounts. One amount:
/// its style as written. More: the first one's side and spacing, the first
/// digit groups written, and the decimal mark those groups imply (`,` beside
/// `.` groups, else `.`), or with no groups the first decimal mark written,
/// else `.`.
///
/// Groups that are neither `.` nor `,` (a space, `_`, `'`) pick the mark as
/// though there were none, so `1 000,00 kr` shows as written. hledger pairs
/// `.` with them once the commodity has a second amount, showing
/// `1 000.00 kr` for a number it read with a decimal comma.
fn settle_style(settling: Settling) -> AmountStyle {
    if !settling.several {
        return settling.first;
    }
    let decimal_mark = match settling.groups.as_deref() {
        Some(groups) if matches!(groups.mark, '.' | ',') => {
            super::default_display_mark(Some(groups))
        }
        _ => settling.mark.unwrap_or('.'),
    };
    AmountStyle {
        decimal_mark: Some(decimal_mark),
        digit_groups: settling.groups,
        ..settling.first
    }
}

/// Call `visit` on every amount the journal holds: posting amounts with their
/// costs and lot costs, balance assertions, periodic and auto-posting rule
/// amounts, and `P` prices. Time transactions are left alone (hours are
/// never a declared money commodity's amounts).
fn visit_amounts(
    journal: &mut Journal,
    visit: &mut dyn FnMut(&mut Amount) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut each = |amount: &mut Amount| -> Result<(), ParseError> {
        visit(amount)?;
        if let Some(cost) = amount.cost.as_deref_mut() {
            visit(&mut cost.amount)?;
        }
        if let Some(lot_cost) = amount.lot.as_deref_mut().and_then(|lot| lot.cost.as_mut()) {
            visit(&mut lot_cost.amount)?;
            visit(&mut lot_cost.basis)?;
        }
        Ok(())
    };
    let postings = journal
        .transactions
        .iter_mut()
        .flat_map(|transaction| &mut transaction.postings)
        .chain(
            journal
                .periodic_transactions
                .iter_mut()
                .flat_map(|periodic| &mut periodic.postings),
        );
    for posting in postings {
        for amount in &mut posting.amounts {
            each(amount)?;
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            each(&mut assertion.amount)?;
        }
    }
    for posting in journal
        .auto_rules
        .iter_mut()
        .flat_map(|rule| &mut rule.postings)
    {
        match &mut posting.amount {
            AutoAmount::Fixed(amount)
            | AutoAmount::Scale {
                commodity: Some(amount),
                ..
            } => each(amount)?,
            AutoAmount::Scale {
                commodity: None, ..
            }
            | AutoAmount::Inferred => {}
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            each(&mut assertion.amount)?;
        }
    }
    // `P` prices are NOT visited here: they live in a compact table that
    // cannot lend out `&mut Amount`s. `canonicalise` and
    // `apply_styles` handle them on their own.
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::decimal::Dec;
    use crate::model::{
        Amount, AmountStyle, AutoAmount, Commodity, CommoditySide, CostKind, DigitGroups,
        FindingKind, Journal,
    };
    use crate::parse::{check_transaction_balances, parse_journal, parse_journal_with_styles};
    use std::sync::Arc;

    fn journal(text: &str) -> crate::model::Journal {
        parse_journal(text, "t.journal").expect("parses")
    }

    #[test]
    fn a_later_symbol_only_declaration_keeps_the_style_and_merges_tags() {
        let j = journal(concat!(
            "commodity 1.000,00 EUR  ; kind: cash, desk: 1\n",
            "commodity EUR  ; desk: 2\n",
        ));
        assert_eq!(j.commodity_styles.len(), 1);
        assert_eq!(j.commodity_styles[0].1.decimal_mark, Some(','));
        let tags: Vec<(&str, &str)> = j.commodity_tags[0]
            .1
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(tags, [("desk", "2"), ("kind", "cash"), ("desk", "1")]);
    }

    #[test]
    fn the_last_declared_style_styles_every_amount() {
        let j = journal(concat!(
            "commodity $1,000.00\n",
            "2026-01-01 x\n    a  $5\n    b\n",
            "commodity $1000.0\n",
        ));
        let style = &j.transactions[0].postings[0].amounts[0].style;
        assert_eq!(style.digit_groups, None);
        assert_eq!(style.precision, 0, "each amount keeps its own precision");
    }

    #[test]
    fn aliased_amounts_balance_and_infer_in_the_canonical_commodity() {
        let j = journal(concat!(
            "commodity USD 1.00  ; alias: $\n",
            "2026-01-01 x\n    a  $100\n    b  -100 USD\n",
            "2026-01-02 y\n    a  $5.50\n    b\n",
        ));
        assert!(check_transaction_balances(&j).expect("checks").is_empty());
        let inferred = &j.transactions[1].postings[1].amounts;
        assert_eq!(inferred.len(), 1);
        assert_eq!(inferred[0].commodity, Commodity("USD".into()));
        assert_eq!(inferred[0].quantity, Dec::new(-550, 2));
    }

    #[test]
    fn prices_rules_and_assertions_are_canonicalised() {
        let j = journal(concat!(
            "commodity USD 1.00  ; alias: $\n",
            "commodity 1.00 hrs  ; alias: 60 min\n",
            "P 2026-01-01 AAPL $160\n",
            "P 2026-01-01 min $2\n",
            "~ monthly from 2026-01 to 2026-03\n    expenses:rent  $1000\n    assets:cash\n",
            "= expenses:rent\n    (budget:rent)  $-1000\n",
            "2026-01-05 x\n    assets:cash  $0 = $-50\n    equity  0 USD\n",
        ));
        let usd = Commodity("USD".into());
        assert_eq!(j.prices.to_directives()[0].price.commodity, usd);
        // One minute costs $2, so one hour costs $120.
        assert_eq!(
            j.prices.to_directives()[1].commodity,
            Commodity("hrs".into())
        );
        assert_eq!(j.prices.to_directives()[1].price.quantity, Dec::new(120, 0));
        let periodic = &j.periodic_transactions[0].postings;
        assert_eq!(periodic[0].amounts[0].commodity, usd);
        assert_eq!(periodic[1].amounts[0].commodity, usd);
        assert_eq!(periodic[1].amounts[0].quantity, Dec::new(-1000, 0));
        let AutoAmount::Fixed(amount) = &j.auto_rules[0].postings[0].amount else {
            panic!("a fixed amount");
        };
        assert_eq!(amount.commodity, usd);
        let assertion = j.transactions[0].postings[0]
            .balance_assertion
            .as_ref()
            .expect("assertion");
        assert_eq!(assertion.amount.commodity, usd);
    }

    #[test]
    fn a_unit_alias_divides_and_scales_its_cost() {
        let j = journal(concat!(
            "commodity 1.00 hrs  ; alias: 60 min\n",
            "2026-01-01 x\n    a  30 min @ $1\n    b  10 min @ $1\n    c\n",
        ));
        let postings = &j.transactions[0].postings;
        let exact = &postings[0].amounts[0];
        assert_eq!((exact.quantity, exact.style.precision), (Dec::new(5, 1), 2));
        let cost = exact.cost.as_deref().expect("cost");
        assert_eq!(
            (cost.kind, cost.amount.quantity),
            (CostKind::Unit, Dec::new(60, 0))
        );
        let repeating = &postings[1].amounts[0];
        assert_eq!(repeating.quantity, Dec::new(1_666_666_667, 10));
        assert_eq!(repeating.style.precision, 8);
        let cost = repeating.cost.as_deref().expect("cost");
        assert_eq!(
            (cost.kind, cost.amount.quantity),
            (CostKind::Total, Dec::new(10, 0))
        );
        assert_eq!(postings[2].amounts[0].quantity, Dec::new(-40, 0));
    }

    #[test]
    fn refused_aliases_are_findings_and_the_first_declaration_wins() {
        let j = journal(concat!(
            "commodity USD  ; alias: $\n",
            "commodity CAD  ; alias: $\n",
            "commodity $  ; alias: D\n",
            "2026-01-01 x\n    a  $1\n    b  D1\n    c\n",
        ));
        let lines: Vec<u32> = j
            .findings
            .iter()
            .filter(|finding| finding.kind == FindingKind::Strict)
            .map(|finding| finding.line)
            .collect();
        assert_eq!(lines, [2, 3]);
        let amounts = &j.transactions[0].postings;
        assert_eq!(amounts[0].amounts[0].commodity, Commodity("USD".into()));
        assert_eq!(amounts[1].amounts[0].commodity, Commodity("D".into()));
    }

    /// Every posting amount of `j` (inferred ones too), in file order.
    fn posted(j: &Journal) -> Vec<&Amount> {
        j.transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .flat_map(|posting| &posting.amounts)
            .collect()
    }

    /// A style's format: side, spacing, decimal mark, group mark and sizes.
    type Format = (CommoditySide, bool, Option<char>, Option<(char, Vec<u8>)>);

    fn format(style: &AmountStyle) -> Format {
        (
            style.side,
            style.spaced,
            style.decimal_mark,
            style
                .digit_groups
                .as_deref()
                .map(|groups| (groups.mark, groups.sizes.clone())),
        )
    }

    #[test]
    fn an_undeclared_commodity_takes_one_style_from_its_amounts() {
        // The side from the first amount, the groups (and so the mark) from
        // the first that has them; each amount keeps its value and places.
        let j = journal(concat!(
            "2026-01-01 a\n    x  EUR10.0\n    y\n",
            "2026-01-02 b\n    x  1.000,123 EUR\n    y\n",
        ));
        let amounts = posted(&j);
        for amount in &amounts {
            assert_eq!(
                format(&amount.style),
                (CommoditySide::Left, false, Some(','), Some(('.', vec![3])))
            );
        }
        let values: Vec<(Dec, u32)> = amounts
            .iter()
            .map(|amount| (amount.quantity, amount.style.precision))
            .collect();
        assert_eq!(
            values,
            [
                (Dec::new(100, 1), 1),
                (Dec::new(-100, 1), 1),
                (Dec::new(1_000_123, 3), 3),
                (Dec::new(-1_000_123, 3), 3),
            ]
        );
    }

    #[test]
    fn without_groups_the_first_written_mark_wins_and_groups_imply_one() {
        let first_mark = journal(concat!(
            "2026-01-01 a\n    x  10 EUR\n    y\n",
            "2026-01-02 b\n    x  EUR3,5\n    y\n",
        ));
        assert!(
            posted(&first_mark).iter().all(
                |amount| format(&amount.style) == (CommoditySide::Right, true, Some(','), None)
            )
        );
        let grouped = journal(concat!(
            "2026-01-01 a\n    x  10,5 EUR\n    y\n",
            "2026-01-02 b\n    x  EUR 1,000.00\n    y\n",
        ));
        assert!(posted(&grouped).iter().all(|amount| format(&amount.style)
            == (CommoditySide::Right, true, Some('.'), Some((',', vec![3])))));
        assert_eq!(posted(&grouped)[0].quantity, Dec::new(105, 1));
        let unmarked = journal("2026-01-01 a\n    x  10 EUR\n    y  -20 EUR\n    z\n");
        assert!(
            posted(&unmarked)
                .iter()
                .all(|amount| amount.style.decimal_mark == Some('.'))
        );
    }

    #[test]
    fn a_lone_amount_keeps_its_style_and_styles_its_costs() {
        // hledger: `-1712 D` has no decimal mark, and the `D` cost takes that
        // style with its own eight places.
        let j = journal("2010-01-01 x\n    A  55.3653 C @ 30.92189512 D\n    A  -1712 D\n");
        let amounts = posted(&j);
        assert_eq!(amounts[0].style.decimal_mark, Some('.'));
        assert_eq!(amounts[1].style.decimal_mark, None);
        let cost = amounts[0].cost.as_deref().expect("cost");
        assert_eq!(format(&cost.amount.style), format(&amounts[1].style));
        assert_eq!(cost.amount.style.precision, 8);
        // One amount written with groups and no mark keeps them, markless.
        let grouped = journal("2026-01-01 a\n    x  1,000,000 X @@ $2\n    y  $-2\n");
        assert_eq!(
            format(&posted(&grouped)[0].style),
            (CommoditySide::Right, true, None, Some((',', vec![3, 3])))
        );
    }

    #[test]
    fn an_inferred_amount_counts_but_lends_no_format() {
        // `10 X` with an inferred `-10 X` is two amounts: a mark is settled.
        let counted = journal("2026-01-01 a\n    x  10 X\n    y\n");
        assert!(
            posted(&counted)
                .iter()
                .all(|amount| amount.style.decimal_mark == Some('.'))
        );
        // The inferred `-4 EUR` comes first but has the cost's style; the
        // written `EUR 5,00` gives the commodity its style, cost included.
        let j = journal(concat!(
            "2026-01-01 swap\n    assets:from  $5 @@ 4 EUR\n    equity\n",
            "2026-01-02 opening\n    assets:to  EUR 5,00\n    equity\n",
        ));
        let euro = (CommoditySide::Left, true, Some(','), None);
        let txn = &j.transactions[0];
        assert_eq!(format(&txn.postings[1].amounts[0].style), euro);
        let cost = txn.postings[0].amounts[0].cost.as_deref().expect("cost");
        assert_eq!(format(&cost.amount.style), euro);
    }

    #[test]
    fn prices_count_first_and_are_styled_too() {
        let j = journal(concat!(
            "P 2026-01-01 X 2000 EUR\n",
            "2026-01-02 b\n    x  EUR 1.000,00\n    y\n",
        ));
        let euro = (CommoditySide::Right, true, Some(','), Some(('.', vec![3])));
        assert!(
            posted(&j)
                .iter()
                .all(|amount| format(&amount.style) == euro)
        );
        assert_eq!(format(&j.prices.to_directives()[0].price.style), euro);
    }

    #[test]
    fn costs_and_assertions_are_styled_but_do_not_count() {
        let j = journal(concat!(
            "2026-01-01 a\n    x  5 EUR\n    y  -5 EUR\n",
            "2026-01-02 b\n    x  2 X @ 1.000,50 EUR\n    y  -2 X @ 1.000,50 EUR\n",
            "2026-01-03 c\n    x  0 X = 5,00 EUR\n",
        ));
        let plain = (CommoditySide::Right, true, Some('.'), None);
        let cost = j.transactions[1].postings[0].amounts[0]
            .cost
            .as_deref()
            .expect("cost");
        assert_eq!(format(&cost.amount.style), plain);
        assert_eq!(cost.amount.quantity, Dec::new(100_050, 2));
        let assertion = j.transactions[2].postings[0]
            .balance_assertion
            .as_ref()
            .expect("assertion");
        assert_eq!(format(&assertion.amount.style), plain);
        // A commodity only costs mention keeps each cost's own style.
        let only_costs = journal("2026-01-01 a\n    x  2 X @ 1,5 GBP\n    y  -2 X @ 1.50 GBP\n");
        let marks: Vec<Option<char>> = only_costs.transactions[0]
            .postings
            .iter()
            .map(|posting| {
                posting.amounts[0]
                    .cost
                    .as_deref()
                    .expect("cost")
                    .amount
                    .style
                    .decimal_mark
            })
            .collect();
        assert_eq!(marks, [Some(','), Some('.')]);
    }

    #[test]
    fn space_groups_keep_the_written_decimal_mark() {
        // hledger would pair `.` with the space groups here (`1 000.00 kr`).
        let j = journal("2026-01-01 a\n    x  1 000,00 kr\n    y\n");
        assert!(posted(&j).iter().all(|amount| format(&amount.style)
            == (CommoditySide::Right, true, Some(','), Some((' ', vec![3])))));
    }

    #[test]
    fn periodic_amounts_settle_only_a_commodity_nothing_else_does() {
        let j = journal(concat!(
            "~ monthly\n    expenses:rent  $1,000.00\n    assets:cash  $-1000\n",
            "~ monthly\n    expenses:food  10 EUR\n    assets:cash\n",
            "2026-01-01 a\n    x  EUR 5,5\n    y\n",
        ));
        let rules = &j.periodic_transactions;
        let dollars = (CommoditySide::Left, false, Some('.'), Some((',', vec![3])));
        assert_eq!(format(&rules[0].postings[1].amounts[0].style), dollars);
        // `EUR` is posted: its entries settle it, and they style the rule.
        assert_eq!(
            format(&rules[1].postings[0].amounts[0].style),
            (CommoditySide::Left, true, Some(','), None)
        );
    }

    #[test]
    fn only_a_written_mark_counts_under_a_decimal_mark_directive() {
        // hledger 2.0.99 and 1.52: `decimal-mark ,` says how to read a
        // number, not how a commodity shows.
        let j = journal(concat!(
            "decimal-mark ,\n",
            "2026-01-01 a\n    x  2 AAA\n    y  -2 AAA\n",
            "2026-01-02 b\n    x  3,5 BBB\n    y  -3 BBB\n    z\n",
            "2026-01-03 c\n    x  1.000 CCC\n    y  -1000 CCC\n",
            "2026-01-04 d\n    x  7 DDD\n    y  -7 EEE\n",
        ));
        let mark_of = |commodity: &str| -> Vec<Format> {
            posted(&j)
                .iter()
                .filter(|amount| amount.commodity.0 == commodity)
                .map(|amount| format(&amount.style))
                .collect()
        };
        let plain = |mark| (CommoditySide::Right, true, mark, None);
        assert_eq!(mark_of("AAA"), vec![plain(Some('.')); 2]);
        assert_eq!(mark_of("BBB"), vec![plain(Some(',')); 3]);
        let grouped = (CommoditySide::Right, true, Some(','), Some(('.', vec![3])));
        assert_eq!(mark_of("CCC"), [grouped.clone(), grouped]);
        assert_eq!(posted(&j)[5].quantity, Dec::new(1000, 0));
        // A lone amount keeps its own style: no mark at all.
        assert_eq!(mark_of("DDD"), [plain(None)]);
        assert_eq!(mark_of("EEE"), [plain(None)]);
    }

    #[test]
    fn a_balance_assignment_counts_once_assigned() {
        // hledger settles its styles again after balancing: the assigned
        // `2000 USD` and the leg inferred beside it are two amounts.
        let j = journal("2026-01-01 opening\n    equity:opening\n    assets:cash  = 2000 USD\n");
        let amounts = posted(&j);
        assert_eq!(amounts.len(), 2);
        assert!(
            amounts
                .iter()
                .all(|amount| amount.style.decimal_mark == Some('.'))
        );
    }

    #[test]
    fn lot_tracking_settles_the_legs_it_infers() {
        // The parser balances this at cost (`-3000 EUR`); lot tracking, as
        // hledger 2 does, gives the equity leg `-2 AAA`, a second AAA amount.
        let raw = journal(concat!(
            "decimal-mark ,\n",
            "2026-01-15\n",
            "    assets:broker:{2026-01-15, 1.500 EUR}    2 AAA\n",
            "    equity:opening-balances\n",
        ));
        assert_eq!(posted(&raw)[0].style.decimal_mark, None);
        let served = crate::lots::apply_journal(&raw);
        let amounts = posted(&served);
        let units: Vec<(Dec, Option<char>)> = amounts
            .iter()
            .map(|amount| (amount.quantity, amount.style.decimal_mark))
            .collect();
        assert_eq!(
            units,
            [(Dec::new(2, 0), Some('.')), (Dec::new(-2, 0), Some('.'))]
        );
    }

    #[test]
    fn a_generated_gain_does_not_count() {
        // hledger adds the gain posting after it settles its styles: `$` has
        // one amount, the inferred cash leg, and keeps its markless style.
        // hledger 2.0.99 prints `$-100` and `$-2.50` with no mark.
        let raw = journal(concat!(
            "commodity A  ; lots:\n",
            "2026-01-15 buy\n    assets:x1    1 A {$100}\n    assets:cash\n",
            "2026-02-17 transfer with priced fee\n    assets:x1  -1 A\n",
            "    expenses:fees  0.05 A @ $150\n    assets:x2  0.95 A\n",
        ));
        let served = crate::lots::apply_journal(&raw);
        let gain = served.transactions[1]
            .postings
            .iter()
            .find(|posting| posting.account.0 == "revenues:gain")
            .expect("a gain posting");
        assert!(gain.generated.is_some());
        assert_eq!(gain.amounts[0].quantity, Dec::new(-250, 2));
        let dollars: Vec<Option<char>> = posted(&served)
            .iter()
            .filter(|amount| amount.commodity.0 == "$")
            .map(|amount| amount.style.decimal_mark)
            .collect();
        assert_eq!(dollars, [None, None]);
    }

    #[test]
    fn a_declared_or_lent_style_is_not_settled_again() {
        let declared = journal(concat!(
            "commodity 1000 EUR\n",
            "2026-01-01 a\n    x  5 EUR\n    y\n",
        ));
        assert!(
            posted(&declared)
                .iter()
                .all(|amount| amount.style.decimal_mark
                    == declared.commodity_styles[0].1.decimal_mark)
        );
        let lent = AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some(','),
            digit_groups: Some(Arc::new(DigitGroups {
                mark: '.',
                sizes: vec![3],
            })),
            precision: 2,
        };
        let j = parse_journal_with_styles(
            "2026-01-01 a\n    x  $5\n    y  $-5\n",
            "s.journal",
            &[(Commodity("$".into()), lent.clone())],
        )
        .expect("parses");
        assert!(
            posted(&j)
                .iter()
                .all(|amount| format(&amount.style) == format(&lent))
        );
    }
}
