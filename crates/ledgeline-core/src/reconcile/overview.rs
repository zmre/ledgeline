//! Which accounts can be reconciled, and how each stands.

use super::checkpoint::Checkpoints;
use super::draft::Drafts;
use super::periods::{PeriodState, check_periods};
use crate::assertions::effective_date;
use crate::decimal::Dec;
use crate::holdings::Currencies;
use crate::model::{Commodity, Journal};
use crate::reports::{AccountType, account_decls_from, declared_types};
use crate::view::Classes;
use crate::view::cash::{BalanceKind, statement_kind};
use std::collections::BTreeMap;

/// What sort of statement an account gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountKind {
    /// Cash: a bank account.
    Bank,
    /// A liability that isn't long-term.
    Card,
    /// Any other asset or liability: a loan, a receivable.
    Other,
}

/// The newest statement of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newest {
    pub date: String,
    pub statement: Option<Dec>,
    pub state: PeriodState,
    /// Its closing entry, in [`Journal::transactions`].
    pub position: usize,
}

/// One account and commodity a person could have a statement for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub account: String,
    pub commodity: Commodity,
    pub kind: AccountKind,
    /// A liability: its statement says what is owed, as a positive number.
    pub owed: bool,
    pub reconciled: Option<Newest>,
    /// How many entries are dated after the newest statement, by today.
    pub since: usize,
    /// What the books hold today.
    pub balance: Dec,
    /// The day of its last entry, by today.
    pub last: Option<String>,
    /// One of its statements no longer matches.
    pub changed: bool,
}

/// Every account to offer as of `today`, most in need first: a statement that
/// no longer matches, one half done, then banks and cards by how much has
/// happened since the last one, then the rest.
///
/// Money only: what is held in shares has no statement balance to match. An
/// account whose parent has statements that take it in is part of the parent.
///
/// # Errors
/// [`crate::DecError`] when a balance overflows.
pub fn overview(
    journal: &Journal,
    drafts: &Drafts,
    today: &str,
) -> Result<Vec<Standing>, crate::DecError> {
    let checkpoints = Checkpoints::find(journal);
    let periods = check_periods(journal, &checkpoints);
    let classes = Classes::of(journal);
    let declared = declared_types(&account_decls_from(&journal.accounts));
    let currencies = Currencies::from_declared(&journal.transactions, &declared)
        .with_currency_tags(&journal.commodity_tags);

    let mut found: BTreeMap<(&str, &str), Option<Standing>> = BTreeMap::new();
    let new = |account: &str, commodity: &Commodity| {
        let newest = checkpoints
            .latest(account, commodity)
            .and_then(|newest| checkpoints.all().iter().position(|one| one == newest))
            .map(|at| &periods[at]);
        let (is_asset, owed) = (
            classes.is_type(account, AccountType::Asset),
            classes.is_type(account, AccountType::Liability),
        );
        let offered =
            newest.is_some() || (is_asset || owed) && currencies.is_currency(&commodity.0);
        offered.then(|| Standing {
            account: newest
                .map_or(account, |newest| &newest.checkpoint.account.0)
                .to_string(),
            commodity: commodity.clone(),
            kind: match statement_kind(account, &classes) {
                Some(BalanceKind::Cash) => AccountKind::Bank,
                Some(BalanceKind::Liability) => AccountKind::Card,
                None => AccountKind::Other,
            },
            owed,
            reconciled: newest.map(|newest| Newest {
                date: newest.checkpoint.date.clone(),
                statement: newest.checkpoint.statement,
                state: newest.state,
                position: newest.checkpoint.position,
            }),
            since: 0,
            balance: Dec::zero(),
            last: None,
            changed: false,
        })
    };
    for checkpoint in checkpoints.all() {
        let key = (
            checkpoint.account.0.as_str(),
            checkpoint.commodity.0.as_str(),
        );
        found
            .entry(key)
            .or_insert_with(|| new(key.0, &checkpoint.commodity));
    }
    // By the account posted to: whose statement it is on, its own or a parent's.
    let mut counted: BTreeMap<(&str, &str), Option<(&str, &str)>> = BTreeMap::new();
    for txn in &journal.transactions {
        for posting in txn.postings.iter().filter(|p| p.generated.is_none()) {
            let date = effective_date(txn, posting);
            if date > today {
                continue;
            }
            for amount in &posting.amounts {
                let key = (posting.account.0.as_str(), amount.commodity.0.as_str());
                let into = *counted.entry(key).or_insert_with(|| {
                    let newest = checkpoints.latest(key.0, &amount.commodity);
                    let into = newest.map_or(key, |newest| {
                        (newest.account.0.as_str(), newest.commodity.0.as_str())
                    });
                    let standing = found
                        .entry(into)
                        .or_insert_with(|| new(into.0, &amount.commodity));
                    standing.is_some().then_some(into)
                });
                let Some(Some(standing)) = into.and_then(|into| found.get_mut(&into)) else {
                    continue;
                };
                standing.balance = standing.balance.add(amount.quantity)?;
                if standing
                    .reconciled
                    .as_ref()
                    .is_none_or(|newest| date > newest.date.as_str())
                {
                    standing.since += 1;
                }
                if standing.last.as_deref().is_none_or(|last| last < date) {
                    standing.last = Some(date.to_string());
                }
            }
        }
    }
    let mut all: Vec<Standing> = found.into_values().flatten().collect();
    for standing in &mut all {
        standing.changed = periods.iter().any(|period| {
            period.checkpoint.account.0 == standing.account
                && period.checkpoint.commodity == standing.commodity
                && matches!(period.state, PeriodState::Off(_))
        });
    }
    all.sort_by_cached_key(|standing| {
        let half_done = drafts
            .first(&standing.account, &standing.commodity)
            .is_some();
        let need = if standing.changed {
            0
        } else if half_done {
            1
        } else if standing.kind != AccountKind::Other {
            2
        } else {
            3
        };
        (
            need,
            std::cmp::Reverse(standing.since),
            standing.account.clone(),
            standing.commodity.0.clone(),
        )
    });
    Ok(all)
}
