//! Whole-journal display metadata served on `/api/journal` (plan 26 B1): the
//! one style rule reports format with, the one "dominant commodity" rule, and
//! the journal's size and date span. Computed on the engine so no client has to
//! walk every transaction to learn them.
//!
//! Both rules are ports of the TypeScript the SPA used to run over its full
//! copy of the journal, and `fixtures/journal-meta/cases.json` — captured from
//! that TypeScript before it was deleted — pins them.

use crate::decimal::Dec;
use crate::model::{Amount, AmountStyle, Commodity, DigitGroups, Journal, Transaction};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The display style reports use per commodity.
///
/// **The rule:** the style of the commodity's FIRST posting amount (file order;
/// costs and balance assertions are not posting amounts), with its precision
/// raised to the most decimal places any posting amount of that commodity was
/// written with — raised, never lowered. When the commodity has a declared
/// style ([`Journal::commodity_styles`], the same table `/api/journal`'s
/// `commodityStyles` serves) that declared style IS the first-seen style, its
/// precision a floor exactly as the SPA's normalizer treats it.
///
/// Why raise: the first-seen style is right for rendering one posting but wrong
/// for an aggregated total — if the first `AAPL` was written `10 AAPL`, a
/// 19.5-share total would round to `20 AAPL`. Other amounts' declared
/// precisions are deliberately not consulted: cost/conversion postings carry
/// inflated precisions that hledger's own display does not use.
///
/// An INFERRED amount (an elided posting's) raises the precision only for a
/// commodity no written amount has: hledger 2 no longer lets inferred amounts
/// affect display precision, so `3 AAPL @ $10.333` with an elided cash leg
/// leaves `$` at the places of the `$` amounts written elsewhere (plan 55
/// WP4, verified on 2.0; 1.52 widened `$` to three places).
///
/// An UNDECLARED commodity's digit grouping is not the first amount's but
/// [`digit_grouping`]'s, so a journal that starts with `$300.48` still shows
/// `$12,345.67` totals.
///
/// Commodities that are declared but never posted are absent, as before; a
/// caller asking for one falls back to the declared style itself.
#[must_use]
pub fn report_styles(journal: &Journal) -> BTreeMap<Commodity, AmountStyle> {
    let grouping = digit_grouping(journal);
    let declared: HashMap<&Commodity, &AmountStyle> = journal
        .commodity_styles
        .iter()
        .map(|(commodity, style)| (commodity, style))
        .collect();
    // Written amounts first; an inferred one counts only for a commodity no
    // written amount has (its style and places both).
    // Keyed by BORROWED commodity: cloning the symbol per amount was most of
    // this pass's cost; only the few distinct ones are copied, at the end.
    let mut first_seen: BTreeMap<&Commodity, AmountStyle> = BTreeMap::new();
    let mut first_inferred: BTreeMap<&Commodity, AmountStyle> = BTreeMap::new();
    let mut max_places: HashMap<&Commodity, u32> = HashMap::new();
    let mut inferred_places: HashMap<&Commodity, u32> = HashMap::new();
    for (inferred, amount) in posting_amounts_inferred(journal) {
        let places = amount.quantity.places;
        let (widest, seen) = if inferred {
            (&mut inferred_places, &mut first_inferred)
        } else {
            (&mut max_places, &mut first_seen)
        };
        widest
            .entry(&amount.commodity)
            .and_modify(|max| *max = (*max).max(places))
            .or_insert(places);
        seen.entry(&amount.commodity)
            .or_insert_with(|| match declared.get(&amount.commodity) {
                Some(style) => (*style).clone(),
                None => amount.style.clone(),
            });
    }
    for (commodity, style) in first_inferred {
        first_seen.entry(commodity).or_insert(style);
    }
    first_seen
        .into_iter()
        .map(|(commodity, style)| {
            let max = max_places
                .get(commodity)
                .or_else(|| inferred_places.get(commodity))
                .copied()
                .unwrap_or(0);
            let precision = style.precision.max(max);
            let digit_groups = match grouping.get(commodity) {
                Some(groups) => groups.clone(),
                None => style.digit_groups,
            };
            (
                commodity.clone(),
                AmountStyle {
                    precision,
                    digit_groups,
                    ..style
                },
            )
        })
        .collect()
}

/// The thousands grouping each UNDECLARED posted commodity displays with.
/// A `commodity` directive's style is canonical, so declared commodities are
/// absent and keep theirs.
///
/// **The rule**, over the amounts the journal wrote (file order):
///
/// 1. The first amount written with a grouping gives it, as in hledger 2,
///    which takes the commodity's grouping from the first amount that has one
///    (verified on 2.0 and 1.52: `$300.48` then `$2,500.00` totals as
///    `$15,146.15`).
/// 2. Otherwise, if some amount of 1,000 or more was written without one, the
///    books don't group, and neither does the display.
/// 3. Otherwise nothing has said either way (every amount is under 1,000, or
///    the commodity was only ever inferred): a guess of groups of three, with
///    `,` beside a `.` decimal mark and `.` beside a `,` one. hledger shows no
///    grouping here; a total that grows past 1,000 reads better with one.
#[must_use]
pub fn digit_grouping(journal: &Journal) -> HashMap<Commodity, Option<Arc<DigitGroups>>> {
    #[derive(Default)]
    struct Seen {
        groups: Option<Arc<DigitGroups>>,
        ungrouped_thousands: bool,
        decimal_mark: Option<char>,
    }
    let thousand = Dec::new(1000, 0);
    let declared: Vec<&Commodity> = journal
        .commodity_styles
        .iter()
        .map(|(commodity, _)| commodity)
        .collect();
    let mut seen: HashMap<&Commodity, Seen> = HashMap::new();
    for (inferred, amount) in posting_amounts_inferred(journal) {
        if declared.contains(&&amount.commodity) {
            continue;
        }
        let entry = seen.entry(&amount.commodity).or_default();
        if inferred {
            continue;
        }
        entry.decimal_mark = entry.decimal_mark.or(amount.style.decimal_mark);
        match &amount.style.digit_groups {
            Some(groups) if entry.groups.is_none() => entry.groups = Some(Arc::clone(groups)),
            None if amount.quantity.abs().is_ok_and(|size| size >= thousand) => {
                entry.ungrouped_thousands = true;
            }
            _ => {}
        }
    }
    seen.into_iter()
        .map(|(commodity, seen)| {
            let groups = match seen {
                Seen {
                    groups: Some(groups),
                    ..
                } => Some(groups),
                Seen {
                    ungrouped_thousands: true,
                    ..
                } => None,
                Seen { decimal_mark, .. } => Some(Arc::new(DigitGroups {
                    mark: if decimal_mark == Some(',') { '.' } else { ',' },
                    sizes: vec![3],
                })),
            };
            (commodity.clone(), groups)
        })
        .collect()
}

/// The journal's most-used commodity — the ONE rule for "which commodity is
/// this journal in" (the edit form's default, a chart's fallback when a view
/// has nothing of its own to rank).
///
/// **The rule:** count posting amounts per commodity, the empty (bare-number)
/// commodity `""` included; the highest count wins, a tie going to the
/// commodity seen first in file order. `$` for a journal with no posted
/// commodity at all.
///
/// Posting count rather than value, because values in different commodities
/// cannot be compared without prices, and rather than "first seen", because one
/// opening-balance posting in a foreign currency must not repaint the journal.
///
/// `""` counts like any other commodity: books written in bare numbers are in
/// `""`, and answering `$` for them labelled their totals in a currency they
/// never use and valued every bare amount as an unpriced `$` holding.
#[must_use]
pub fn dominant_commodity(journal: &Journal) -> String {
    most_posted_commodity(&journal.transactions, |_| true).unwrap_or_else(|| "$".to_string())
}

/// [`dominant_commodity`]'s count over `txns`, among the commodities `keep`
/// accepts; `None` when none of them is posted. Holdings uses it to pick a
/// valuation commodity for a book with no prices, among its currencies.
#[must_use]
pub fn most_posted_commodity(txns: &[Transaction], keep: impl Fn(&str) -> bool) -> Option<String> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut slot: HashMap<&str, usize> = HashMap::new();
    for amount in written_amounts(txns).map(|(_, amount)| amount) {
        let symbol = amount.commodity.0.as_str();
        if !keep(symbol) {
            continue;
        }
        let index = *slot.entry(symbol).or_insert_with(|| {
            counts.push((symbol, 0));
            counts.len() - 1
        });
        counts[index].1 += 1;
    }
    // `max_by_key` keeps the LAST maximum; fold so the FIRST-seen wins a tie.
    counts
        .iter()
        .fold(None::<(&str, usize)>, |best, &(symbol, count)| match best {
            Some((_, best_count)) if best_count >= count => best,
            _ => Some((symbol, count)),
        })
        .map(|(symbol, _)| symbol.to_string())
}

/// The earliest and latest primary transaction dates, `None` for an empty
/// journal. Dates are ISO `YYYY-MM-DD`, so string order is date order.
#[must_use]
pub fn date_span(journal: &Journal) -> Option<(&str, &str)> {
    let mut dates = journal.transactions.iter().map(|txn| txn.date.as_str());
    let first = dates.next()?;
    Some(dates.fold((first, first), |(lo, hi), date| {
        (lo.min(date), hi.max(date))
    }))
}

/// [`written_amounts`] over the journal's transactions, each with whether the
/// parser inferred it (an elided posting's amount).
fn posting_amounts_inferred(journal: &Journal) -> impl Iterator<Item = (bool, &Amount)> {
    written_amounts(&journal.transactions)
}

/// Every posting amount in `txns`, each with whether the parser inferred it
/// (an elided posting's amount). A posting an `=` rule generated is left out:
/// its exact product (`$333.33 * 0.1` is `$33.333`) is not a precision anyone
/// typed, and hledger's own reports keep `$-33.33` for it (verified
/// 2026-10-28, `bal --auto`).
fn written_amounts(txns: &[Transaction]) -> impl Iterator<Item = (bool, &Amount)> {
    txns.iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| posting.generated.is_none())
        .flat_map(|posting| {
            posting
                .amounts
                .iter()
                .map(|amount| (posting.elided, amount))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    fn journal(text: &str) -> Journal {
        parse_journal(text, "t.journal").expect("parses")
    }

    #[test]
    fn dominant_is_the_most_posted_commodity_first_seen_on_a_tie() {
        let j = journal(
            "2026-01-01 a\n    x  10 EUR\n    y  -10 EUR\n\n2026-01-02 b\n    x  $1\n    y  $-1\n",
        );
        assert_eq!(dominant_commodity(&j), "EUR");
        let j =
            journal("2026-01-01 a\n    x  10 EUR\n    y\n\n2026-01-02 b\n    x  $1\n    y  $-1\n");
        // `y`'s elided amount is inferred as EUR, so EUR still has two.
        assert_eq!(dominant_commodity(&j), "EUR");
    }

    #[test]
    fn dominant_defaults_to_dollars_only_when_nothing_is_posted() {
        assert_eq!(dominant_commodity(&journal("")), "$");
        assert_eq!(
            dominant_commodity(&journal("commodity 1,000.00\n")),
            "$",
            "a declaration alone posts nothing"
        );
    }

    #[test]
    fn bare_number_books_are_in_the_empty_commodity() {
        let bare = "2026-01-01 a\n    x  10\n    y  -10\n";
        assert_eq!(dominant_commodity(&journal(bare)), "");
        let declared = format!("commodity 1,000.00\n\n{bare}");
        assert_eq!(dominant_commodity(&journal(&declared)), "");
    }

    #[test]
    fn bare_numbers_compete_with_symbols_by_posting_count() {
        // Two bare amounts against one `$` pair's two: a tie, so the first
        // seen (bare) wins; one more `$` posting tips it.
        let tie = "2026-01-01 a\n    x  10\n    y  -10\n\n2026-01-02 b\n    x  $1\n    y  $-1\n";
        assert_eq!(dominant_commodity(&journal(tie)), "");
        let more = format!("{tie}\n2026-01-03 c\n    x  $1\n    z  $1\n    y  $-2\n");
        assert_eq!(dominant_commodity(&journal(&more)), "$");
    }

    #[test]
    fn most_posted_commodity_honours_the_filter() {
        let j = journal(
            "2026-01-01 a\n    x  10 AAPL\n    y  -10 AAPL\n\n2026-01-02 b\n    x  5\n    y\n",
        );
        assert_eq!(
            most_posted_commodity(&j.transactions, |_| true).as_deref(),
            Some("AAPL")
        );
        assert_eq!(
            most_posted_commodity(&j.transactions, |c| c != "AAPL").as_deref(),
            Some("")
        );
        assert_eq!(most_posted_commodity(&j.transactions, |_| false), None);
    }

    #[test]
    fn report_style_precision_is_raised_to_the_widest_amount() {
        let j = journal(
            "2026-01-01 a\n    x  10 AAPL\n    y  -10 AAPL\n\n2026-01-02 b\n    x  9.5 AAPL\n    y  -9.5 AAPL\n",
        );
        let styles = report_styles(&j);
        assert_eq!(styles[&Commodity("AAPL".into())].precision, 1);
    }

    #[test]
    fn inferred_amounts_raise_precision_only_where_nothing_was_written() {
        // hledger 2.0 shows `$-32.5` here, where 1.52 showed `$-32.499`: the
        // elided leg's three places come from a cost, not from anything typed.
        let j = journal(concat!(
            "2026-01-01 buy\n    x  3 AAPL @ $10.333\n    cash\n\n",
            "2026-01-02 b\n    e  $1.5\n    cash  $-1.5\n",
        ));
        assert_eq!(report_styles(&j)[&Commodity("$".into())].precision, 1);
        // With no `$` written anywhere, the inferred places are all there is.
        let j = journal("2026-01-01 buy\n    x  3 AAPL @ $10.333\n    cash\n");
        assert_eq!(report_styles(&j)[&Commodity("$".into())].precision, 3);
    }

    fn dollar_groups(text: &str) -> Option<(char, Vec<u8>)> {
        digit_grouping(&journal(text))[&Commodity("$".into())]
            .as_deref()
            .map(|groups| (groups.mark, groups.sizes.clone()))
    }

    #[test]
    fn grouping_comes_from_the_first_grouped_amount_not_the_first_amount() {
        // hledger 2.0 and 1.52 total these as `$15,146.15`.
        let text = concat!(
            "2026-01-01 a\n    x  $300.48\n    cash\n\n",
            "2026-01-02 b\n    x  $2,500.00\n    cash\n\n",
            "2026-01-03 c\n    y  $12345.67\n    cash\n",
        );
        assert_eq!(dollar_groups(text), Some((',', vec![3])));
        let styles = report_styles(&journal(text));
        let style = &styles[&Commodity("$".into())];
        assert_eq!(
            crate::display::format_amount("$", Dec::new(1_514_615, 2), style, 2),
            "$15,146.15"
        );
    }

    #[test]
    fn books_that_write_thousands_without_separators_stay_ungrouped() {
        let text =
            "2026-01-01 a\n    x  $300.48\n    cash\n\n2026-01-02 b\n    x  $2500\n    cash\n";
        assert_eq!(dollar_groups(text), None);
    }

    #[test]
    fn with_nothing_to_go_on_grouping_is_guessed_from_the_decimal_mark() {
        assert_eq!(
            dollar_groups("2026-01-01 a\n    x  $300.48\n    cash\n"),
            Some((',', vec![3]))
        );
        let j = journal("2026-01-01 a\n    x  1,50 EUR\n    cash\n");
        let eur = digit_grouping(&j)[&Commodity("EUR".into())].clone();
        assert_eq!(eur.map(|groups| groups.mark), Some('.'));
    }

    #[test]
    fn a_declared_commodity_keeps_its_own_grouping() {
        let j = journal("commodity $1000.00\n\n2026-01-01 a\n    x  $300.48\n    cash\n");
        assert!(!digit_grouping(&j).contains_key(&Commodity("$".into())));
        assert_eq!(report_styles(&j)[&Commodity("$".into())].digit_groups, None);
    }

    #[test]
    fn date_span_is_min_and_max_not_file_order() {
        let j = journal("2026-03-01 a\n    x  $1\n    y\n\n2026-01-15 b\n    x  $1\n    y\n");
        assert_eq!(date_span(&j), Some(("2026-01-15", "2026-03-01")));
        assert_eq!(date_span(&journal("")), None);
    }
}
