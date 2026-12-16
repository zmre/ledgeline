//! Costs inferred from amounts: an entry balanced by two commodities with no
//! `@`/`@@` written is a conversion, and hledger infers the cost that
//! balances it ("Inferring cost from amounts" in its manual).
//!
//! ```journal
//! 2026-01-01
//!     assets:eur   -90 EUR      ; hledger reads -90 EUR @@ $100
//!     assets:usd   $100
//! ```
//!
//! # Where it runs
//!
//! [`apply_journal`] is a pass over a parsed journal, like
//! [`crate::lots::apply_journal`] and [`crate::auto::apply_journal`]: the
//! parser's journal stays as the files write it (the editor writes from it),
//! and the journal Ledgeline serves and reports from gets the inferred costs,
//! each marked [`Cost::inferred`]. hledger infers them on every read, so
//! `-B`/`--value=cost`, the prices it infers from costs and its JSON all see
//! them, while `hledger print` (without `-x`) shows the entry as written. The
//! journal view does the same ([`crate::model::Amount::shown_cost`]), and the
//! writers leave an inferred cost out ([`crate::model::Amount::written_cost`]).
//!
//! The order, as hledger runs it: lot tracking first (it infers the costs of
//! the entries it handles itself, preferring the lot side,
//! `crate::lots`), then this pass, then `--auto`, whose `*N` amounts copy
//! the matched posting's cost, inferred or not; then this pass again, for a
//! balanced-virtual pair a rule generated on its own (`[a]  *1` /
//! `[b]  -90 EUR`). A group that already balances, or holds a cost, is left
//! alone, so a second run changes nothing else.
//!
//! [`make_costs_explicit`] is the same inference for a writer that wants the
//! cost in the file (an import), so hledger reading the written entry gets the
//! numbers it would have inferred.
//!
//! # The rules
//!
//! Verified against hledger 2.0.99 and 1.52 (`print -x`, `print -O json`,
//! `bal -B`), 2026-12-15, on invented journals, and pinned by the tests below
//! and `tests/implied_costs.rs`. Each balancing group (the real postings, the
//! `[balanced virtual]` ones) is judged on its own; `(virtual)` postings are
//! never balanced, so never get a cost.
//!
//! - **When.** Every posting of the group has an amount (a balance
//!   assignment's computed amount counts; a leg left blank for hledger to fill
//!   does not, and that leg takes a mixed amount instead), and the group's
//!   amounts, summed as written (a priced amount kept apart by its cost),
//!   leave exactly two non-zero sums, both without a cost and of opposite
//!   signs. Anything else infers nothing: one commodity, three or more, a
//!   priced amount that does not cancel out, or two sums of the same sign
//!   (hledger then reports the entry unbalanced).
//! - **Which posting.** The "from" commodity is the first of the two, in
//!   posting order, among all the group's amounts (one that nets to zero, or
//!   is priced, still counts for the order). Every posting whose only amount
//!   is in it gets the cost, replacing any cost it had.
//! - **`@@` or `@`.** One amount in that commodity in the group: a total
//!   cost, `@@`, the other sum's magnitude (`-90 EUR @@ $100`). Several: a
//!   unit cost, `@`, the other sum divided by this one, negated (`10 AAPL`,
//!   `20 AAPL`, `$-3000.00` read as `@ $100`), exact when it terminates,
//!   else kept at twenty places and shown at eight.
//! - **Style.** The cost takes the other commodity's style; a unit cost's
//!   display precision is the sum of the two commodities' precisions, at
//!   least two, and at least its own places.

use crate::decimal::Dec;
use crate::model::{
    Amount, AmountStyle, Commodity, Cost, CostKind, Generated, Journal, Posting, PostingType,
    Transaction,
};
use std::sync::Arc;

/// The groups that balance on their own.
const GROUPS: [PostingType; 2] = [PostingType::Regular, PostingType::BalancedVirtual];

/// The places an explicit unit cost is written at, at most: what the parser
/// keeps and hledger's JSON shows.
const WRITTEN_MAX_PLACES: u32 = 10;

/// `journal` with every inferable cost inferred (see the module docs).
#[must_use]
pub fn apply_journal(journal: &Journal) -> Journal {
    let changed = inferred_transactions(journal);
    let mut out = journal.clone();
    for (index, txn) in changed {
        out.transactions[index] = txn;
    }
    out
}

/// [`apply_journal`], sharing the journal when no entry needs a cost, which
/// is most books.
#[must_use]
pub fn apply_shared(journal: &Arc<Journal>) -> Arc<Journal> {
    let changed = inferred_transactions(journal);
    if changed.is_empty() {
        return Arc::clone(journal);
    }
    let mut out = (**journal).clone();
    for (index, txn) in changed {
        out.transactions[index] = txn;
    }
    Arc::new(out)
}

/// [`apply_journal`] over a borrowed or owned journal, copying a borrowed one
/// only when an entry needs a cost.
#[must_use]
pub fn apply_cow(journal: std::borrow::Cow<'_, Journal>) -> std::borrow::Cow<'_, Journal> {
    let changed = inferred_transactions(&journal);
    if changed.is_empty() {
        return journal;
    }
    let mut journal = journal;
    let out = journal.to_mut();
    for (index, txn) in changed {
        out.transactions[index] = txn;
    }
    journal
}

/// The entries that gain a cost, with their index.
fn inferred_transactions(journal: &Journal) -> Vec<(usize, Transaction)> {
    journal
        .transactions
        .iter()
        .enumerate()
        .filter_map(|(index, txn)| infer_transaction(txn).map(|txn| (index, txn)))
        .collect()
}

/// `txn` with its inferred costs, or `None` when it needs none.
#[must_use]
pub fn infer_transaction(txn: &Transaction) -> Option<Transaction> {
    if lot_tracked(txn) {
        return None;
    }
    let plans: Vec<(PostingType, Plan)> = GROUPS
        .iter()
        .filter_map(|&group| plan(txn, group).map(|plan| (group, plan)))
        .collect();
    if plans.is_empty() {
        return None;
    }
    let mut out = txn.clone();
    for (group, plan) in plans {
        for posting in out.postings.iter_mut().filter(|p| p.ptype == group) {
            if let [only] = posting.amounts.as_mut_slice()
                && only.commodity == plan.from
            {
                only.cost = Some(Box::new(plan.cost.clone()));
            }
        }
    }
    Some(out)
}

/// `txn` with the costs hledger would infer written out: the same postings
/// and amounts as [`infer_transaction`], with each cost no longer marked
/// inferred, so a writer puts it in the file. A unit cost that does not
/// terminate is written at ten places, what hledger reads it back at. An
/// entry that needs no cost comes back unchanged.
#[must_use]
pub fn make_costs_explicit(txn: &Transaction) -> Transaction {
    let Some(mut out) = infer_transaction(txn) else {
        return txn.clone();
    };
    for amount in out.postings.iter_mut().flat_map(|p| p.amounts.iter_mut()) {
        if let Some(cost) = amount.cost.as_deref_mut()
            && cost.inferred
        {
            cost.inferred = false;
            if cost.amount.quantity.places > WRITTEN_MAX_PLACES {
                cost.amount.quantity = cost.amount.quantity.rounded_even(WRITTEN_MAX_PLACES);
            }
        }
    }
    out
}

/// Would hledger infer a conversion cost for `group` of `txn`? A group that
/// leaves two commodities unbalanced balances only then. Lot tracking's own
/// inference has the same shape, so an entry it handles is judged the same
/// way here; its finer refusals are its own findings ([`crate::lots`]).
pub(crate) fn infers_cost(txn: &Transaction, group: PostingType) -> bool {
    plan(txn, group).is_some()
}

/// An entry hledger 2's lot tracking handles, which infers its costs itself
/// ([`crate::lots`]): a lot annotation, or a posting lot tracking read or
/// generated.
fn lot_tracked(txn: &Transaction) -> bool {
    txn.postings.iter().any(|posting| {
        posting.lot.is_some()
            || matches!(posting.generated.as_deref(), Some(Generated::Lots))
            || posting.amounts.iter().any(|amount| amount.lot.is_some())
    })
}

/// What one group's inference does: the cost every posting in `from` gets.
struct Plan {
    from: Commodity,
    cost: Cost,
}

/// One commodity's unpriced sum within a group.
struct Unpriced<'a> {
    total: Dec,
    /// The first contributing amount, whose commodity and style the sum has.
    first: &'a Amount,
    /// The widest precision among the contributions.
    precision: u32,
}

/// The sum key of a priced amount: its commodity, the cost's commodity, and
/// the unit cost (`None` for a total, whose amounts sum together).
type PricedKey<'a> = (&'a Commodity, &'a Commodity, Option<Dec>);

/// The cost `group` of `txn` would get, if any (see the module docs).
fn plan(txn: &Transaction, group: PostingType) -> Option<Plan> {
    // Iterated, not collected: this runs over every entry of every read.
    let postings = || txn.postings.iter().filter(move |p| p.ptype == group);
    if postings().any(|posting| posting.elided && !posting.is_balance_assignment()) {
        return None;
    }
    let amounts = || postings().flat_map(|posting: &Posting| &posting.amounts);
    // A cheap exit for the common entry, in one commodity with no cost.
    let first = amounts().next()?;
    if amounts().all(|amount| amount.cost.is_none() && amount.commodity == first.commodity) {
        return None;
    }

    let mut unpriced: Vec<Unpriced<'_>> = Vec::new();
    let mut priced: Vec<(PricedKey<'_>, Dec)> = Vec::new();
    for amount in amounts() {
        match amount.cost.as_deref() {
            Some(cost) => {
                let key = (
                    &amount.commodity,
                    &cost.amount.commodity,
                    (cost.kind == CostKind::Unit).then(|| cost.amount.quantity.normalized()),
                );
                match priced.iter_mut().find(|(have, _)| *have == key) {
                    Some((_, total)) => *total = total.add(amount.quantity).ok()?,
                    None => priced.push((key, amount.quantity)),
                }
            }
            None => match unpriced
                .iter_mut()
                .find(|sum| sum.first.commodity == amount.commodity)
            {
                Some(sum) => {
                    sum.total = sum.total.add(amount.quantity).ok()?;
                    sum.precision = sum.precision.max(amount.style.precision);
                }
                None => unpriced.push(Unpriced {
                    total: amount.quantity,
                    first: amount,
                    precision: amount.style.precision,
                }),
            },
        }
    }
    if priced.iter().any(|(_, total)| !total.is_zero()) {
        return None;
    }
    let [a, b] = unpriced
        .iter()
        .filter(|sum| !sum.total.is_zero())
        .collect::<Vec<_>>()[..]
    else {
        return None;
    };
    if a.total.mantissa.signum() == b.total.mantissa.signum() {
        return None;
    }
    let first_seen = amounts()
        .map(|amount| &amount.commodity)
        .find(|commodity| **commodity == a.first.commodity || **commodity == b.first.commodity)?;
    let (from, to) = if *first_seen == a.first.commodity {
        (a, b)
    } else {
        (b, a)
    };
    let from_count = amounts()
        .filter(|amount| amount.commodity == from.first.commodity)
        .count();
    let cost = if from_count == 1 {
        Cost {
            kind: CostKind::Total,
            // A total is kept as its magnitude; the amount's sign applies.
            amount: cost_amount(to, to.total.abs().ok()?, to.precision),
            inferred: true,
        }
    } else {
        let (unit, exact) = crate::lots::divide(to.total, from.total)?;
        let unit = unit.neg().ok()?;
        let own_places = if exact {
            unit.normalized().places
        } else {
            crate::lots::MAX_DISPLAY_PRECISION
        };
        let precision = from
            .precision
            .saturating_add(to.precision)
            .max(2)
            .max(own_places);
        Cost {
            kind: CostKind::Unit,
            amount: cost_amount(to, unit, precision),
            inferred: true,
        }
    };
    Some(Plan {
        from: from.first.commodity.clone(),
        cost,
    })
}

/// `quantity` of the `to` sum's commodity, in its style at `precision`.
fn cost_amount(to: &Unpriced<'_>, quantity: Dec, precision: u32) -> Amount {
    Amount {
        commodity: to.first.commodity.clone(),
        quantity,
        style: AmountStyle {
            precision,
            ..to.first.style.clone()
        },
        cost: None,
        lot: None,
        commodity_as_written: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;

    /// A quantity without trailing zeros (`100`, `0.9`, `-90`).
    fn plain(quantity: Dec) -> String {
        let q = quantity.normalized();
        let digits = q.mantissa.unsigned_abs().to_string();
        let sign = if q.mantissa < 0 { "-" } else { "" };
        let places = q.places as usize;
        if places == 0 {
            return format!("{sign}{digits}");
        }
        let padded = format!("{digits:0>width$}", width = places + 1);
        let (whole, fraction) = padded.split_at(padded.len() - places);
        format!("{sign}{whole}.{fraction}")
    }

    fn served(text: &str) -> Journal {
        apply_journal(&parse_journal(text, "costs.journal").expect("parses"))
    }

    /// Each posting's amounts as `print -x` shows them, without styles.
    fn shown(txn: &Transaction) -> Vec<String> {
        txn.postings
            .iter()
            .map(|posting| {
                let amounts: Vec<String> = posting
                    .amounts
                    .iter()
                    .map(|amount| {
                        let mut out = format!("{} {}", plain(amount.quantity), amount.commodity.0);
                        if let Some(cost) = amount.cost.as_deref() {
                            let op = match cost.kind {
                                CostKind::Unit => "@",
                                CostKind::Total => "@@",
                            };
                            let mark = if cost.inferred { " (inferred)" } else { "" };
                            out.push_str(&format!(
                                " {op} {} {}{mark}",
                                plain(cost.amount.quantity),
                                cost.amount.commodity.0
                            ));
                        }
                        out
                    })
                    .collect();
                format!("{} {}", posting.account.0, amounts.join(", "))
            })
            .collect()
    }

    fn only(text: &str) -> Vec<String> {
        let journal = served(text);
        assert_eq!(journal.transactions.len(), 1);
        shown(&journal.transactions[0])
    }

    #[test]
    fn one_posting_per_commodity_gets_a_total_cost_on_the_first() {
        assert_eq!(
            only("2026-01-01\n    assets:eur  -90 EUR\n    assets:usd  $100\n"),
            ["assets:eur -90 EUR @@ 100 $ (inferred)", "assets:usd 100 $"]
        );
        assert_eq!(
            only("2026-01-01\n    assets:usd  $100\n    assets:eur  -90 EUR\n"),
            [
                "assets:usd 100 $ @@ 90 EUR (inferred)",
                "assets:eur -90 EUR"
            ]
        );
    }

    #[test]
    fn several_postings_in_the_first_commodity_get_a_unit_cost() {
        let journal = served(
            "2026-01-03\n    assets:a  10 AAPL\n    assets:b  20 AAPL\n    assets:c  10 AAPL\n    \
             assets:cash  $-4000.00\n",
        );
        let txn = &journal.transactions[0];
        assert_eq!(
            shown(txn)[..3],
            [
                "assets:a 10 AAPL @ 100 $ (inferred)",
                "assets:b 20 AAPL @ 100 $ (inferred)",
                "assets:c 10 AAPL @ 100 $ (inferred)",
            ]
        );
        let cost = txn.postings[0].amounts[0].cost.as_deref().expect("cost");
        // AAPL written at 0 places, $ at 2: precision 2.
        assert_eq!(cost.amount.style.precision, 2);
    }

    #[test]
    fn a_unit_cost_that_does_not_terminate_shows_eight_places() {
        let journal = served(
            "2026-02-02\n    assets:a  2 AAPL\n    assets:b  1 AAPL\n    assets:cash  $-100.00\n",
        );
        let cost = journal.transactions[0].postings[0].amounts[0]
            .cost
            .as_deref()
            .expect("cost")
            .clone();
        assert_eq!(cost.kind, CostKind::Unit);
        assert_eq!(cost.amount.style.precision, 8);
        assert_eq!(
            cost.amount.quantity.rounded_even(10),
            Dec::new(333_333_333_333, 10)
        );
    }

    #[test]
    fn a_commodity_that_nets_to_zero_still_sets_the_order() {
        assert_eq!(
            only(
                "2026-04-04\n    assets:x  $1\n    assets:y  $-1\n    assets:d  $100\n    \
                 assets:c  -90 EUR\n"
            ),
            [
                "assets:x 1 $ @ 0.9 EUR (inferred)",
                "assets:y -1 $ @ 0.9 EUR (inferred)",
                "assets:d 100 $ @ 0.9 EUR (inferred)",
                "assets:c -90 EUR",
            ]
        );
    }

    #[test]
    fn a_cancelling_priced_pair_is_repriced_with_the_rest() {
        let lines = only(
            "2026-04-01\n    assets:a  5 EUR @ $1\n    assets:b  -5 EUR @ $1\n    assets:c  -90 \
             EUR\n    assets:d  $100\n",
        );
        assert!(
            lines[0].starts_with("assets:a 5 EUR @ 1.1111111111"),
            "{lines:?}"
        );
        assert!(
            lines[2].starts_with("assets:c -90 EUR @ 1.1111111111"),
            "{lines:?}"
        );
    }

    #[test]
    fn nothing_is_inferred_where_hledger_infers_nothing() {
        for text in [
            // One commodity.
            "2026-01-01\n    a  $1\n    b  $-1\n",
            // Already priced.
            "2026-01-01\n    a  -90 EUR @@ $100\n    b  $100\n",
            // A leg left blank: it takes a mixed amount instead.
            "2026-01-05\n    a  -90 EUR\n    b  $100\n    c\n",
            // Three commodities (hledger refuses it).
            "2026-01-06\n    a  -90 EUR\n    b  $100\n    c  -5 GBP\n",
            // Two sums of the same sign (hledger refuses it).
            "2026-02-08\n    a  90 EUR\n    b  $100\n    c  -1 EUR\n    d  $-1\n",
            // A priced amount that does not cancel (hledger refuses it).
            "2026-02-07\n    a  10 AAPL @ $5\n    b  -50 EUR\n    c  $-50\n    d  $100\n",
        ] {
            let raw = parse_journal(text, "costs.journal").expect("parses");
            assert_eq!(apply_journal(&raw), raw, "{text}");
        }
    }

    #[test]
    fn each_balancing_group_is_judged_on_its_own() {
        assert_eq!(
            only(
                "2026-02-04\n    assets:x  $10\n    assets:y  $-10\n    [assets:eur]  -90 EUR\n    \
                 [assets:usd]  $100\n    (budget)  5 GBP\n"
            ),
            [
                "assets:x 10 $",
                "assets:y -10 $",
                "assets:eur -90 EUR @@ 100 $ (inferred)",
                "assets:usd 100 $",
                "budget 5 GBP",
            ]
        );
    }

    #[test]
    fn a_balance_assignment_counts_as_an_amount() {
        let journal = served("2026-03-02\n    assets:eur  -90 EUR\n    assets:usd  = $100\n");
        assert_eq!(
            shown(&journal.transactions[0]),
            ["assets:eur -90 EUR @@ 100 $ (inferred)", "assets:usd 100 $"]
        );
    }

    #[test]
    fn applying_twice_changes_nothing_more() {
        let once = served("2026-01-01\n    assets:eur  -90 EUR\n    assets:usd  $100\n");
        assert_eq!(apply_journal(&once), once);
    }

    #[test]
    fn a_journal_needing_no_cost_is_shared() {
        let raw = Arc::new(parse_journal("2026-01-01\n    a  $1\n    b\n", "c.journal").unwrap());
        assert!(Arc::ptr_eq(&apply_shared(&raw), &raw));
    }

    #[test]
    fn explicit_costs_are_not_marked_and_stop_at_ten_places() {
        let raw = parse_journal(
            "2026-02-02\n    assets:a  2 AAPL\n    assets:b  1 AAPL\n    assets:cash  $-100.00\n",
            "c.journal",
        )
        .unwrap();
        let explicit = make_costs_explicit(&raw.transactions[0]);
        let cost = explicit.postings[0].amounts[0]
            .cost
            .as_deref()
            .expect("cost");
        assert!(!cost.inferred);
        assert_eq!(cost.amount.quantity, Dec::new(333_333_333_333, 10));
        let plain = parse_journal("2026-01-01\n    a  $1\n    b  $-1\n", "c.journal").unwrap();
        assert_eq!(
            make_costs_explicit(&plain.transactions[0]),
            plain.transactions[0]
        );
    }
}
