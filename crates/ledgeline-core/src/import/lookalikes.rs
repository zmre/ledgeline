//! Entries of an import that look like ones the journal has already, under no
//! id they share: typed by hand, imported from the bank, or since changed in
//! the program they come from.
//!
//! Two of three things have to agree, in an account both move: who, when and
//! how much. How much and when, or all three, is the same day and the same
//! amount. How much and who allows [`WINDOW_DAYS`] between them, because a bank
//! dates a check when it is paid. Who and when is an entry whose amount was
//! corrected in one place, so there the two have to name the same payee, not
//! only share a word.
//!
//! It is a question for a person, never an answer: two like purchases on one
//! day are two purchases.

use crate::decimal::Dec;
use crate::feeds::dupes::tokens;
use crate::model::{Posting, Transaction};
use crate::reports::periods::days_between;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// How far apart two entries with the same payee and amount may be, in days.
pub const WINDOW_DAYS: i64 = 5;

/// What two entries have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Same {
    Payee,
    Date,
    Amount,
}

/// A new entry and the one of the journal it looks like, by their places in
/// what [`find`] was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookalike {
    pub new: usize,
    pub held: usize,
    /// The line of each that moves the same account.
    pub legs: (usize, usize),
    pub same: Vec<Same>,
}

/// How alike two entries are, the nearest first.
type Rank = (u8, i64);

/// Which of `new` look like one of `held`, in `new`'s order. Each of either is
/// in one pair at most, the most alike first.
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
    let new_moves: Vec<Vec<usize>> = new.iter().map(|txn| moves(txn)).collect();
    let mut by_amount: HashMap<Moved<'_>, Vec<(usize, usize)>> = HashMap::new();
    let mut by_day: HashMap<(&str, &str), Vec<(usize, usize)>> = HashMap::new();
    for (at, txn) in held.iter().enumerate() {
        for leg in moves(txn) {
            let posting = &txn.postings[leg];
            for moved in Moved::of(posting) {
                by_amount.entry(moved).or_default().push((at, leg));
            }
            let day = by_day.entry((&posting.account.0, &txn.date)).or_default();
            day.push((at, leg));
        }
    }

    let mut words: HashMap<&str, HashSet<String>> = HashMap::new();
    for txn in new.iter().chain(held) {
        words
            .entry(&txn.description)
            .or_insert_with(|| tokens(&txn.description));
    }
    let mut pairs: Vec<(Rank, Lookalike)> = Vec::new();
    for (at, txn) in new.iter().enumerate() {
        let mut seen: HashSet<usize> = HashSet::new();
        for &leg in &new_moves[at] {
            let posting = &txn.postings[leg];
            let same_amount = Moved::of(posting).filter_map(|moved| by_amount.get(&moved));
            let same_day = by_day.get(&(posting.account.0.as_str(), txn.date.as_str()));
            let amounts = same_amount.flatten().map(|&other| (other, true));
            let days = same_day.into_iter().flatten().map(|&other| (other, false));
            for ((other, its_leg), amount) in amounts.chain(days) {
                if !amount && seen.contains(&other) {
                    continue;
                }
                let candidate = held[other];
                let alike = Alike {
                    amount,
                    days: days_between(&candidate.date, &txn.date).abs(),
                    payee: payees(txn, candidate, &words),
                };
                if amount {
                    seen.insert(other);
                }
                if let Some((rank, same)) = alike.rank() {
                    pairs.push((
                        rank,
                        Lookalike {
                            new: at,
                            held: other,
                            legs: (leg, its_leg),
                            same,
                        },
                    ));
                }
            }
        }
    }
    pairs.sort_by_key(|(rank, pair)| (*rank, pair.new, pair.held));
    let (mut used, mut claimed) = (HashSet::new(), HashSet::new());
    let mut found: Vec<Lookalike> = pairs
        .into_iter()
        .filter_map(|(_, pair)| {
            if used.contains(&pair.new) || claimed.contains(&pair.held) {
                return None;
            }
            used.insert(pair.new);
            claimed.insert(pair.held);
            Some(pair)
        })
        .collect();
    found.sort_by_key(|pair| pair.new);
    found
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Payees {
    Same,
    /// They share a word.
    Alike,
    Different,
}

fn payees(a: &Transaction, b: &Transaction, words: &HashMap<&str, HashSet<String>>) -> Payees {
    let (a, b) = (&*a.description, &*b.description);
    if !a.trim().is_empty() && a.trim().to_lowercase() == b.trim().to_lowercase() {
        return Payees::Same;
    }
    match (words.get(a), words.get(b)) {
        (Some(a), Some(b)) if !a.is_disjoint(b) => Payees::Alike,
        _ => Payees::Different,
    }
}

struct Alike {
    amount: bool,
    days: i64,
    payee: Payees,
}

impl Alike {
    /// How alike the two are, and in what, when it is enough.
    fn rank(&self) -> Option<(Rank, Vec<Same>)> {
        let payee = self.payee != Payees::Different;
        let (order, same) = match (payee, self.days == 0, self.amount) {
            (true, true, true) => (0, vec![Same::Payee, Same::Date, Same::Amount]),
            (false, true, true) => (1, vec![Same::Date, Same::Amount]),
            (true, false, true) if self.days <= WINDOW_DAYS => (2, vec![Same::Payee, Same::Amount]),
            (true, true, false) if self.payee == Payees::Same => (3, vec![Same::Payee, Same::Date]),
            _ => return None,
        };
        Some(((order, self.days), same))
    }
}

#[cfg(test)]
#[path = "lookalikes_tests.rs"]
mod tests;
