//! `change:` and `balance:`: terms a report tests its rows by, after adding
//! them up, rather than its postings (hledger's `querySplitRowTerms` and
//! `matchesRowAmounts`, hledger 2.0.99). A balance report tests each
//! account's change over the report and its balance at the end, a
//! register each posting (or period) and the running balance after it, an
//! account register each transaction's change to the account and the
//! balance after it, and `print` each entry's sum at cost, for both.

use super::tree::{AmountTest, Node, Term, has_term, simplify};
use crate::decimal::Dec;
use crate::reports::mixed_amount::MixedAmount;

/// The `change:` and `balance:` terms of a query, all of which a row must
/// pass.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowQuery(Vec<RowTerm>);

/// One `change:` or `balance:` term, possibly negated.
#[derive(Debug, Clone, PartialEq)]
struct RowTerm {
    negated: bool,
    /// `balance:`, else `change:`.
    balance: bool,
    test: AmountTest,
}

impl RowQuery {
    /// Whether there are no row terms (every row passes).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a `balance:` term is among them: the report then needs each
    /// row's balance from the start, whatever it shows (hledger's
    /// `queryHasBalance`).
    #[must_use]
    pub fn has_balance(&self) -> bool {
        self.0.iter().any(|term| term.balance)
    }

    /// Whether a row with this `change` and `balance` (costs set aside, so
    /// one quantity per commodity) passes every term. An amount passes a
    /// term when one of its commodities does (with the term's commodity,
    /// only that one is compared); none at all compares as a zero.
    #[must_use]
    pub fn matches(&self, change: &MixedAmount, balance: &MixedAmount) -> bool {
        self.0.iter().all(|term| {
            let amount = if term.balance { balance } else { change };
            let passes = if amount.is_empty() {
                term.test.admits_quantity("", Dec::zero())
            } else {
                amount
                    .iter()
                    .any(|(commodity, quantity)| term.test.admits_quantity(&commodity.0, *quantity))
            };
            passes != term.negated
        })
    }
}

/// `node`'s row terms and the rest of it (hledger's `querySplitRowTerms`):
/// a row term may be negated, and joined to the rest only by AND.
pub(super) fn split(node: Node) -> Result<(RowQuery, Node), String> {
    fn conjuncts(node: Node, into: &mut Vec<Node>) {
        match node {
            Node::And(qs) => qs.into_iter().for_each(|q| conjuncts(q, into)),
            other => into.push(other),
        }
    }
    /// The row term `node` is, through its negations.
    fn row_term(node: &Node, negated: bool) -> Option<RowTerm> {
        match node {
            Node::Not(q) => row_term(q, !negated),
            Node::Term(Term::Change(test)) => Some(RowTerm {
                negated,
                balance: false,
                test: test.clone(),
            }),
            Node::Term(Term::Balance(test)) => Some(RowTerm {
                negated,
                balance: true,
                test: test.clone(),
            }),
            _ => None,
        }
    }
    let mut all = Vec::new();
    conjuncts(node, &mut all);
    let mut rows = Vec::new();
    let mut others = Vec::new();
    for node in all {
        match row_term(&node, false) {
            Some(term) => rows.push(term),
            None => others.push(node),
        }
    }
    if others.iter().any(|node| {
        has_term(node, &|term| {
            matches!(term, Term::Change(_) | Term::Balance(_))
        })
    }) {
        return Err(
            "change: and balance: can only be combined with other query terms by AND \
                    (not inside OR, a negated group, any: or all:)"
                .to_string(),
        );
    }
    Ok((RowQuery(rows), simplify(Node::And(others))))
}
