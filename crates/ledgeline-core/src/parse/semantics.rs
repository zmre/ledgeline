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
//! the parser has already used it. [`apply_declared_styles`].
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
    Amount, AmountStyle, AutoAmount, Commodity, CommodityAlias, CostKind, Journal, Posting,
    WrittenCommodity,
};
use crate::price_table::AliasRate;
use std::collections::{BTreeMap, HashMap};

/// The places a non-terminating unit-alias conversion is kept at (hledger
/// 2's JSON reports such a quantity at ten).
pub(crate) const UNIT_PLACES: u32 = 10;

/// The display precision hledger 2 gives a non-terminating conversion.
const REPEATING_PRECISION: u32 = 8;

/// Apply every journal-wide commodity rule to a freshly parsed journal.
///
/// # Errors
/// [`ParseError`] on decimal overflow while converting or re-inferring.
pub(super) fn finish(journal: &mut Journal) -> Result<(), ParseError> {
    merge_declarations(journal);
    canonicalise(journal)?;
    apply_declared_styles(journal);
    Ok(())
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

/// Style every amount of a declared commodity with its (merged) declared
/// style, keeping each amount's own precision.
fn apply_declared_styles(journal: &mut Journal) {
    if journal.commodity_styles.is_empty() {
        return;
    }
    let declared: BTreeMap<Commodity, AmountStyle> =
        journal.commodity_styles.iter().cloned().collect();
    let _ = visit_amounts(journal, &mut |amount| {
        if let Some(style) = declared.get(&amount.commodity) {
            amount.style = AmountStyle {
                precision: amount.style.precision,
                ..style.clone()
            };
        }
        Ok(())
    });
    journal.prices.restyle(|commodity, style| {
        declared.get(commodity).map(|declared| AmountStyle {
            precision: style.precision,
            ..declared.clone()
        })
    });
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
    // `apply_declared_styles` handle them on their own.
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::decimal::Dec;
    use crate::model::{AutoAmount, Commodity, CostKind, FindingKind};
    use crate::parse::{check_transaction_balances, parse_journal};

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
}
