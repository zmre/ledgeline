//! `hledger print`: the transactions a query selects, whole, in date order.
//!
//! What hledger 2.0.99 does, checked 2026-12-19:
//!
//! - A transaction is printed whole when the query matches it as a whole
//!   ([`Query::matches_transaction`](crate::query::Query::matches_transaction)):
//!   `-b`/`-e`/`-p` against its own date (with `--date2`, its secondary
//!   date, else its own), `date:` against its own date, each `date2:`
//!   against its secondary date, `-C`/`-P`/`-U` against its own mark, `-R`
//!   keeps transactions with a real posting (and doesn't drop their virtual
//!   ones). Checked on hledger 2.0.99, 2026-12-21.
//! - In date order (with `--date2`, secondary date order); transactions on
//!   one date stay in the order they were read (forecast ones after each
//!   file's own). Their dates are printed as written.
//! - `--depth`, `-D`…`-Y` and `-E` change nothing, except that `-D`…`-Y`
//!   split the span `--value=end` values each posting at the end of a
//!   period of ([`super::value`]).
//! - `-B` converts amounts to cost ([`super::cost`]); market values then
//!   value each one on its posting's valuation day.
//! - `--invert` negates every posting amount and balance assertion amount;
//!   a unit cost stays as written.
//! - `--pivot=F[:G…]` replaces each posting's account with its name by the
//!   fields, as `balance` names it ([`super::balance::Pivot`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::hledger::json;
use crate::lots::config::NamedTypes;
use crate::model::{AmountStyle, Commodity, Journal, Posting, Transaction};
use crate::query::Sight;
use crate::report_options::ReportOptions;
use crate::reports::mixed_amount::MixedAmount;

use super::CommandError;
use super::balance::{Pivot, posting_date};
use super::value::Valuer;

/// `hledger print` over `files` (one per `-f`, in order).
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `print` yet (an unsupported query); otherwise what
/// [`super::load`] refuses.
pub fn print(
    files: &[&Journal],
    options: &ReportOptions,
) -> Result<Vec<json::Transaction>, CommandError> {
    refuse_options(options)?;
    let journal = super::load(files, options)?;
    let selector = Selector::new(&journal, options);
    let mut selected: Vec<Transaction> = journal
        .transactions
        .iter()
        .filter(|txn| selector.selects(txn))
        .cloned()
        .collect();
    selected.sort_by(|a, b| sort_date(options, a).cmp(sort_date(options, b)));
    if let Some(pivot) = Pivot::of(&journal, options) {
        for txn in &mut selected {
            rename(txn, &pivot, &|posting| selector.tags_of(posting));
        }
    }
    if let Some(mode) = options.cost {
        for txn in &mut selected {
            to_cost(txn, mode)?;
        }
    }
    if let Some(valuer) = Valuer::over(&journal, options, &selected)? {
        for txn in &mut selected {
            value(txn, &valuer, options.date2)?;
        }
    }
    let printed = Journal {
        transactions: selected,
        ..journal
    };
    let mut transactions = crate::wire::journal_to_print(&printed);
    if options.invert {
        transactions.iter_mut().for_each(invert);
    }
    Ok(transactions)
}

/// Which of one journal's transactions `print` with some options shows,
/// tested one at a time: what the Journal tab's search does with a query.
/// The journal's account and commodity tags and its account types are read
/// once, when it is made.
pub struct Selector<'j> {
    options: &'j ReportOptions,
    account_tags: HashMap<&'j str, &'j [(String, String)]>,
    commodity_tags: HashMap<&'j str, &'j [(String, String)]>,
    types: Arc<NamedTypes>,
    /// The commodities' display styles, read only for a `find:` query.
    styles: Option<BTreeMap<Commodity, AmountStyle>>,
}

impl<'j> Selector<'j> {
    /// What `print` with `options` selects from `journal`.
    #[must_use]
    pub fn new(journal: &'j Journal, options: &'j ReportOptions) -> Self {
        let (account_tags, commodity_tags) = crate::wire::inherited_tag_maps(journal);
        Self {
            options,
            account_tags,
            commodity_tags,
            types: super::load::account_types(journal),
            styles: options
                .query
                .finds()
                .then(|| crate::lots::config::canonical_styles(journal)),
        }
    }

    /// Whether `print` shows `txn`, one of the journal's transactions. An
    /// unsupported query shows none.
    #[must_use]
    pub fn selects(&self, txn: &Transaction) -> bool {
        let tags_of = |posting: &Posting| self.tags_of(posting);
        let sight = Sight {
            inherited: &tags_of,
            names: &|_, posting| vec![posting.account.0.clone()],
            type_of: &|name, _| self.types.account_type(name),
            styles: self.styles.as_ref(),
        };
        selects(self.options, txn, &sight)
    }

    /// `posting`'s tags as a query reads them: its own and its transaction's,
    /// plus its account's and its commodities'.
    fn tags_of(&self, posting: &Posting) -> Vec<(String, String)> {
        crate::wire::posting_tags_for_query(posting, &self.account_tags, &self.commodity_tags)
    }
}

/// What `print` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// The date `print` orders `txn` by: its secondary date with `--date2`
/// (else its own), else its own.
fn sort_date<'t>(options: &ReportOptions, txn: &'t Transaction) -> &'t str {
    match &txn.date2 {
        Some(date2) if options.date2 => date2,
        _ => &txn.date,
    }
}

/// Whether `print` with `options` shows `txn`.
fn selects(options: &ReportOptions, txn: &Transaction, sight: &Sight<'_>) -> bool {
    let secondary = txn.date2.as_deref().unwrap_or(&txn.date);
    let dates = &options.dates;
    let by_period = if options.date2 { secondary } else { &txn.date };
    let in_span = dates
        .period
        .as_ref()
        .is_none_or(|period| period.contains(by_period))
        && dates
            .date
            .as_ref()
            .is_none_or(|date| date.contains(&txn.date))
        && dates.date2.iter().all(|date2| date2.contains(secondary));
    in_span
        && (options.statuses.is_empty() || options.statuses.contains(&txn.status))
        && (!options.real
            || txn
                .postings
                .iter()
                .any(|p| p.ptype == crate::model::PostingType::Regular))
        && options.query.matches_transaction(txn, sight)
        && passes_row_terms(options, txn)
}

/// Whether `txn` passes the query's `change:` and `balance:` terms: an
/// entry has no balance, so both test its sum at cost
/// ([`balancing_sum`]), before valuation or `--invert`.
fn passes_row_terms(options: &ReportOptions, txn: &Transaction) -> bool {
    let rows = options.query.rows();
    rows.is_empty() || balancing_sum(txn).is_ok_and(|sum| rows.matches(&sum, &sum))
}

/// An entry's postings added up as balancing it adds them (hledger's
/// `transactionBalancingSum`): each amount at its cost, unless equity
/// conversion postings stand for the cost (then as written); a gain
/// posting set aside when none do. So zero for an entry that balances
/// exactly, else its tolerated imbalance and its unbalanced virtual
/// postings.
fn balancing_sum(txn: &Transaction) -> Result<MixedAmount, crate::decimal::DecError> {
    let converted = txn.postings.iter().any(|p| p.lot_marks.cost_posting);
    let mut sum = MixedAmount::new();
    for posting in &txn.postings {
        let gain = posting
            .lot
            .as_deref()
            .is_some_and(|lot| lot.role == crate::model::LotRole::Gain);
        if crate::lots::is_assertion_carrier(posting) || (gain && !converted) {
            continue;
        }
        for amount in &posting.amounts {
            let (commodity, quantity) = if posting.lot_marks.cost_posting {
                (&amount.commodity, amount.quantity)
            } else {
                amount.at_cost()?
            };
            sum.accumulate(commodity, quantity)?;
        }
    }
    Ok(sum)
}

/// `txn` at cost ([`super::cost`]): each posting's amounts converted, and
/// the postings a report at cost leaves out dropped.
fn to_cost(
    txn: &mut Transaction,
    mode: crate::report_options::CostMode,
) -> Result<(), CommandError> {
    let postings = std::mem::take(&mut txn.postings);
    for mut posting in postings {
        if let Some(converted) = super::cost::kept_at_cost(&posting, mode, None)? {
            posting.amounts = converted;
            txn.postings.push(posting);
        }
    }
    Ok(())
}

/// `txn` with each posting's amounts valued on its date's valuation day
/// ([`Valuer::day`]; with `--date2` (`date2`), `end` finds the period by
/// the posting's secondary date); a valued amount has no cost, and amounts of one
/// commodity with none are added together, as hledger's do.
fn value(txn: &mut Transaction, valuer: &Valuer<'_>, date2: bool) -> Result<(), CommandError> {
    let days: Vec<String> = txn
        .postings
        .iter()
        .map(|posting| {
            valuer.day(
                posting_date(txn, posting, false),
                posting_date(txn, posting, date2),
            )
        })
        .collect();
    for (posting, day) in txn.postings.iter_mut().zip(days) {
        let valued = posting
            .amounts
            .iter()
            .map(|amount| valuer.amount(amount, &day))
            .collect::<Result<Vec<_>, _>>()?;
        posting.amounts = super::cost::merged(valued)?;
    }
    Ok(())
}

/// Each posting's account replaced with its `--pivot` name.
fn rename(
    txn: &mut Transaction,
    pivot: &Pivot<'_>,
    tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
) {
    let names: Vec<String> = txn
        .postings
        .iter()
        .map(|posting| pivot.name(txn, posting, tags_of))
        .collect();
    for (posting, name) in txn.postings.iter_mut().zip(names) {
        posting.account.0 = name;
    }
}

/// `txn` with every posting amount and balance assertion amount negated.
fn invert(txn: &mut json::Transaction) {
    let negate = |amount: &mut json::Amount| {
        amount.quantity.mantissa = -amount.quantity.mantissa;
        if let Some(cost) = amount.cost.as_deref_mut()
            && cost.kind == crate::model::CostKind::Total
        {
            cost.amount.quantity.mantissa = -cost.amount.quantity.mantissa;
        }
    };
    for posting in &mut txn.postings {
        posting.amount.iter_mut().for_each(negate);
        if let Some(assertion) = &mut posting.balance_assertion {
            assertion.amount.quantity.mantissa = -assertion.amount.quantity.mantissa;
        }
    }
}
