//! Entries of an import that look like ones the journal has already, under no
//! id they share: typed by hand, or imported from the bank.
//!
//! The same amount has to have moved in an account both have. Then the day or
//! the payee has to agree: a payee within [`WINDOW_DAYS`], because a bank dates
//! a check when it is paid. An entry with another amount is another one, or a
//! mistake somebody has to see, so it is never listed.
//!
//! Each entry is in one pair at most: two like purchases on one day are two
//! purchases, and one entry typed for them is one of the two.

use crate::decimal::Dec;
use crate::feeds::dupes::tokens;
use crate::model::{Posting, Transaction};
use crate::reports::periods::days_between;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// How far apart two entries with the same payee and amount may be, in days.
pub const WINDOW_DAYS: i64 = 5;

/// What two entries have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Same {
    Payee,
    Date,
    Amount,
    /// They can be the two sides of one transfer: the same amount on one day,
    /// between the same two accounts. [`find`] doesn't look for those.
    Transfer,
}

/// A new entry and the one of the journal it looks like, by their places in
/// what [`find`] was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookalike {
    pub new: usize,
    pub held: usize,
    /// The line of each that moves the same amount.
    pub legs: (usize, usize),
    pub same: Vec<Same>,
}

/// The entries that move one amount, by day.
type ByDay = BTreeMap<i64, Vec<(usize, usize)>>;

/// Which of `new` look like one of `held`, in `new`'s order. Each of either is
/// in one pair at most, the most alike first: the same day and payee, then the
/// same day, then the same payee, the nearest day first.
///
/// `is_money` says whether an account holds the person's own money: what an
/// entry moved is compared there, since its category is a matter of opinion.
#[must_use]
pub fn find(
    new: &[&Transaction],
    held: &[&Transaction],
    is_money: &dyn Fn(&str) -> bool,
) -> Vec<Lookalike> {
    let moves = |txn: &'_ Transaction| -> Vec<usize> {
        let postings = txn.postings.iter().enumerate();
        postings
            .filter(|(_, posting)| posting.generated.is_none() && !posting.amounts.is_empty())
            .filter(|(_, posting)| is_money(&posting.account.0))
            .map(|(at, _)| at)
            .collect()
    };
    let day = |txn: &Transaction| days_between("1970-01-01", &txn.date);
    let mut by_amount: HashMap<Moved<'_>, ByDay> = HashMap::new();
    for (at, txn) in held.iter().enumerate() {
        for leg in moves(txn) {
            for moved in Moved::of(&txn.postings[leg]) {
                let days = by_amount.entry(moved).or_default();
                days.entry(day(txn)).or_default().push((at, leg));
            }
        }
    }
    let new_moves: Vec<(i64, Vec<usize>)> = new.iter().map(|txn| (day(txn), moves(txn))).collect();
    let mut payees = Payees::default();
    let mut found: Vec<Option<Lookalike>> = vec![None; new.len()];
    let mut claimed: HashSet<usize> = HashSet::new();
    // One way of being alike at a time, so an entry isn't taken by one it
    // resembles less.
    let near = (1..=WINDOW_DAYS).map(|days| (days, true));
    for (days, by_payee) in [(0, true), (0, false)].into_iter().chain(near) {
        for (at, txn) in new.iter().enumerate() {
            if found[at].is_some() {
                continue;
            }
            let (on, legs) = &new_moves[at];
            let around = if days == 0 {
                vec![*on]
            } else {
                vec![on - days, on + days]
            };
            let candidates = legs.iter().flat_map(|&leg| {
                let moved = Moved::of(&txn.postings[leg]);
                moved
                    .filter_map(|moved| by_amount.get(&moved))
                    .flat_map(|by_day| around.iter().filter_map(|day| by_day.get(day)))
                    .flatten()
                    .map(move |&(other, its_leg)| (other, (leg, its_leg)))
            });
            let first = candidates
                .filter(|(other, _)| !claimed.contains(other))
                .filter(|(other, _)| {
                    !by_payee || payees.alike(&txn.description, &held[*other].description)
                })
                .min_by_key(|(other, _)| *other);
            if let Some((other, legs)) = first {
                claimed.insert(other);
                let same = [
                    by_payee.then_some(Same::Payee),
                    (days == 0).then_some(Same::Date),
                    Some(Same::Amount),
                ];
                found[at] = Some(Lookalike {
                    new: at,
                    held: other,
                    legs,
                    same: same.into_iter().flatten().collect(),
                });
            }
        }
    }
    found.into_iter().flatten().collect()
}

/// An amount one account moved by.
#[derive(PartialEq, Eq, Hash)]
struct Moved<'a> {
    account: &'a str,
    commodity: &'a str,
    quantity: (i128, u32),
}

impl<'a> Moved<'a> {
    fn of(posting: &'a Posting) -> impl Iterator<Item = Self> {
        posting.amounts.iter().map(|amount| {
            let Dec { mantissa, places } = amount.quantity.normalized();
            Self {
                account: &posting.account.0,
                commodity: &amount.commodity.0,
                quantity: (mantissa, places),
            }
        })
    }
}

/// Which descriptions name the same payee, each pair worked out once.
#[derive(Default)]
struct Payees<'a> {
    words: HashMap<&'a str, HashSet<String>>,
    alike: HashMap<(&'a str, &'a str), bool>,
}

impl<'a> Payees<'a> {
    /// They are the same but for case, or share a word.
    fn alike(&mut self, a: &'a str, b: &'a str) -> bool {
        if let Some(&alike) = self.alike.get(&(a, b)) {
            return alike;
        }
        for text in [a, b] {
            self.words.entry(text).or_insert_with(|| tokens(text));
        }
        let is_same = !a.trim().is_empty() && a.trim().to_lowercase() == b.trim().to_lowercase();
        let alike = is_same || !self.words[a].is_disjoint(&self.words[b]);
        self.alike.insert((a, b), alike);
        alike
    }
}

#[cfg(test)]
#[path = "lookalikes_tests.rs"]
mod tests;
